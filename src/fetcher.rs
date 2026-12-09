use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use reqwest::blocking::Client;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, ACCEPT_LANGUAGE, CACHE_CONTROL, USER_AGENT,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const MIRROR_ORIGIN: &str = "https://www.ouchyi.support";
const WORKER_ORIGIN: &str = "https://okx-relay.xkmcr.indevs.in";
const RELAY_HEADER_NAME: &str = "x-okx-relay-key";
const RELAY_HEADER_KEY: Option<&str> = option_env!("OKX_RELAY_KEY");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteMode {
    Auto,
    MirrorOnly,
    WorkerOnly,
}

impl RouteMode {
    pub fn label(self) -> &'static str {
        match self {
            RouteMode::Auto => "自动(镜像→CF)",
            RouteMode::MirrorOnly => "仅镜像站",
            RouteMode::WorkerOnly => "仅CF中转",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeFilter {
    Days3,
    Days7,
    Days30,
    All,
}

impl TimeFilter {
    pub fn label(self) -> &'static str {
        match self {
            TimeFilter::Days3 => "近3天",
            TimeFilter::Days7 => "近7天",
            TimeFilter::Days30 => "近30天",
            TimeFilter::All => "全部时间",
        }
    }

    pub fn max_age_secs(self) -> Option<i64> {
        match self {
            TimeFilter::Days3 => Some(3 * 86_400),
            TimeFilter::Days7 => Some(7 * 86_400),
            TimeFilter::Days30 => Some(30 * 86_400),
            TimeFilter::All => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    All,
    NewListings,
    Jumpstart,
    Latest,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::All => "全部",
            Category::NewListings => "新币上线",
            Category::Jumpstart => "Jumpstart",
            Category::Latest => "最新公告",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Category::All => "全部",
            Category::NewListings => "新币",
            Category::Jumpstart => "打新",
            Category::Latest => "最新",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListingTimeInfo {
    pub listing_ts: Option<i64>,
    pub listing_time_text: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Announcement {
    pub title: String,
    pub url: String,
    pub path: String,
    pub published: String,
    pub published_ts: Option<i64>,
    pub listing_ts: Option<i64>,
    pub listing_time_text: Option<String>,
    pub category: Category,
    pub is_new: bool,
}

impl Announcement {
    /// 判断该公告对应的币种是否已经上市/开盘
    pub fn is_already_listed(&self, now_ts: i64) -> bool {
        if let Some(lts) = self.listing_ts {
            return lts <= now_ts;
        }
        false
    }

    /// 返回距离上市的剩余秒数（仅待上市返回 Some(positive)）
    pub fn countdown_secs(&self, now_ts: i64) -> Option<i64> {
        self.listing_ts.and_then(|lts| {
            let diff = lts - now_ts;
            if diff > 0 {
                Some(diff)
            } else {
                None
            }
        })
    }
}

#[derive(Debug, Clone)]
pub struct FetchReport {
    pub items: Vec<Announcement>,
    pub detail_cache: HashMap<String, ListingTimeInfo>,
    pub geo_warning: Option<String>,
    pub route_summary: String,
    pub errors: Vec<String>,
    pub fetched_at: String,
}

const TARGET_PATHS: &[(Category, &str)] = &[
    (
        Category::NewListings,
        "/zh-hans/help/section/announcements-new-listings",
    ),
    (
        Category::Jumpstart,
        "/zh-hans/help/section/announcements-jumpstart",
    ),
    (
        Category::Latest,
        "/zh-hans/help/section/announcements-latest-announcements",
    ),
];

fn build_client(timeout_secs: u64, allow_invalid_certs: bool) -> Result<Client, String> {
    let mut headers = HeaderMap::new();
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(
            "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
        ),
    );
    headers.insert(
        ACCEPT,
        HeaderValue::from_static(
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        ),
    );
    headers.insert(
        ACCEPT_LANGUAGE,
        HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));

    Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(true)
        .danger_accept_invalid_certs(allow_invalid_certs)
        .http1_only()
        .default_headers(headers)
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

fn fetch_raw_html(
    client: &Client,
    origin: &str,
    path: &str,
    ts: i64,
    with_relay_key: bool,
) -> Result<(String, bool), String> {
    let sep = if path.contains('?') { '&' } else { '?' };
    let req_url = format!("{origin}{path}{sep}_t={ts}");
    let mut req = client.get(&req_url);

    if with_relay_key {
        let key = RELAY_HEADER_KEY
            .filter(|k| !k.is_empty())
            .ok_or_else(|| "APK 未内置 OKX_RELAY_KEY，无法通过 WAF 验证".to_string())?;
        let h_name = HeaderName::from_static(RELAY_HEADER_NAME);
        let h_val = HeaderValue::from_str(key).map_err(|e| format!("请求头格式无效: {e}"))?;
        req = req.header(h_name, h_val);
    }

    let resp = req.send().map_err(|e| format!("网络请求失败: {}", format_error_chain(&e)))?;
    let final_url = resp.url().to_string();
    let upstream_hdr = resp
        .headers()
        .get("x-upstream-url")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let is_us_redirect = final_url.contains("/en-us/") || upstream_hdr.contains("/en-us/");

    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }

    let html = resp.text().map_err(|e| format!("读取响应失败: {e}"))?;
    Ok((html, is_us_redirect))
}

fn fetch_single_origin(
    client: &Client,
    origin: &str,
    path: &str,
    category: Category,
    ts: i64,
    with_relay_key: bool,
) -> Result<(Vec<Announcement>, bool), String> {
    let (html, is_us_redirect) = fetch_raw_html(client, origin, path, ts, with_relay_key)?;
    let link_base = if with_relay_key {
        "https://www.okx.com"
    } else {
        MIRROR_ORIGIN
    };
    let parsed = parse_announcements_from_html(&html, category, link_base);
    if parsed.is_empty() {
        return Err("页面返回成功但未解析到公告条目".to_string());
    }
    Ok((parsed, is_us_redirect))
}

pub fn fetch_all_announcements(
    mode: RouteMode,
    mut detail_cache: HashMap<String, ListingTimeInfo>,
) -> FetchReport {
    let fetched_at = Local::now().format("%H:%M:%S").to_string();
    let mirror_client = match build_client(10, true) {
        Ok(c) => c,
        Err(e) => {
            return FetchReport {
                items: Vec::new(),
                detail_cache,
                geo_warning: None,
                route_summary: "初始化失败".to_string(),
                errors: vec![e],
                fetched_at,
            };
        }
    };
    let worker_client = match build_client(18, false) {
        Ok(c) => c,
        Err(e) => {
            return FetchReport {
                items: Vec::new(),
                detail_cache,
                geo_warning: None,
                route_summary: "初始化失败".to_string(),
                errors: vec![e],
                fetched_at,
            };
        }
    };

    let mut all_items = Vec::new();
    let mut seen_keys = HashSet::new();
    let mut geo_warning = None;
    let mut errors = Vec::new();
    let mut mirror_hits = 0usize;
    let mut worker_hits = 0usize;

    let ts = Local::now().timestamp_millis();

    for &(category, path) in TARGET_PATHS {
        let result = match mode {
            RouteMode::MirrorOnly => {
                fetch_single_origin(&mirror_client, MIRROR_ORIGIN, path, category, ts, false)
                    .map(|r| {
                        mirror_hits += 1;
                        r
                    })
                    .map_err(|e| format!("{} [镜像站]: {e}", category.label()))
            }
            RouteMode::WorkerOnly => {
                fetch_single_origin(&worker_client, WORKER_ORIGIN, path, category, ts, true)
                    .map(|r| {
                        worker_hits += 1;
                        r
                    })
                    .map_err(|e| format!("{} [CF中转]: {e}", category.label()))
            }
            RouteMode::Auto => {
                match fetch_single_origin(&mirror_client, MIRROR_ORIGIN, path, category, ts, false)
                {
                    Ok(r) => {
                        mirror_hits += 1;
                        Ok(r)
                    }
                    Err(mirror_err) => {
                        match fetch_single_origin(
                            &worker_client,
                            WORKER_ORIGIN,
                            path,
                            category,
                            ts,
                            true,
                        ) {
                            Ok(r) => {
                                worker_hits += 1;
                                Ok(r)
                            }
                            Err(worker_err) => Err(format!(
                                "{}: 镜像站失败({mirror_err})，CF中转失败({worker_err})",
                                category.label()
                            )),
                        }
                    }
                }
            }
        };

        match result {
            Ok((parsed, is_us_redirect)) => {
                if is_us_redirect {
                    geo_warning = Some(
                        "检测到当前出口被 OKX 分流至美国站 (/en-us/)，部分全球新币与 Jumpstart 公告可能受限。".to_string(),
                    );
                }
                for item in parsed {
                    let dedup_key = format!("{}|{}", item.category.short_tag(), item.title);
                    if seen_keys.insert(dedup_key) {
                        all_items.push(item);
                    }
                }
            }
            Err(err) => errors.push(err),
        }
    }

    // 针对新币上线和 Jumpstart 公告（最多分析最新 12 篇未缓存正文）提取精确上市/开盘时间
    let use_worker_for_details = match mode {
        RouteMode::WorkerOnly => true,
        RouteMode::MirrorOnly => false,
        RouteMode::Auto => mirror_hits == 0 && worker_hits > 0,
    };

    let mut detail_fetched = 0usize;
    for item in &mut all_items {
        if let Some(cached) = detail_cache.get(&item.path) {
            item.listing_ts = cached.listing_ts;
            item.listing_time_text = cached.listing_time_text.clone();
            continue;
        }

        let should_inspect = matches!(item.category, Category::NewListings | Category::Jumpstart)
            || title_looks_like_listing(&item.title);
        if !should_inspect || detail_fetched >= 12 {
            continue;
        }

        // 先尝试从标题里直接提取时间
        let ref_year = item
            .published_ts
            .and_then(|s| Utc.timestamp_opt(s, 0).single())
            .map(|dt| dt.year())
            .unwrap_or_else(|| Local::now().year());

        let mut info = extract_listing_time_from_text(&item.title, ref_year);

        // 若标题中不含精确上市时间，则拉取公告正文解析
        if info.listing_ts.is_none() && item.path.starts_with('/') {
            detail_fetched += 1;
            let html_res = if use_worker_for_details {
                fetch_raw_html(&worker_client, WORKER_ORIGIN, &item.path, ts, true)
            } else {
                fetch_raw_html(&mirror_client, MIRROR_ORIGIN, &item.path, ts, false).or_else(|_| {
                    if mode == RouteMode::Auto {
                        fetch_raw_html(&worker_client, WORKER_ORIGIN, &item.path, ts, true)
                    } else {
                        Err("skip".to_string())
                    }
                })
            };

            if let Ok((detail_html, _)) = html_res {
                let plain = strip_html_to_text(&detail_html);
                info = extract_listing_time_from_text(&plain, ref_year);
            }
        }

        item.listing_ts = info.listing_ts;
        item.listing_time_text = info.listing_time_text.clone();
        detail_cache.insert(item.path.clone(), info);
    }

    // 排序：待上市的排最前面（按开盘时间从近到远），其余按发布时间从新到旧
    let now_ts = Utc::now().timestamp();
    all_items.sort_by(|a, b| {
        let a_up = a.countdown_secs(now_ts);
        let b_up = b.countdown_secs(now_ts);
        match (a_up, b_up) {
            (Some(da), Some(db)) => da.cmp(&db),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.published_ts.cmp(&a.published_ts),
        }
    });

    let route_summary = match (mirror_hits, worker_hits) {
        (m, 0) if m > 0 => format!("镜像站 ouchyi.support ({m}/3)"),
        (0, w) if w > 0 => format!("CF Workers 中转 ({w}/3)"),
        (m, w) if m > 0 && w > 0 => format!("镜像站({m}) + CF中转({w})"),
        _ => "全部线路失败".to_string(),
    };

    FetchReport {
        items: all_items,
        detail_cache,
        geo_warning,
        route_summary,
        errors,
        fetched_at,
    }
}

fn title_looks_like_listing(title: &str) -> bool {
    let lower = title.to_lowercase();
    title.contains("上线")
        || title.contains("开盘")
        || title.contains("打新")
        || lower.contains("jumpstart")
        || lower.contains("to list")
        || lower.contains("will launch")
}

fn strip_html_to_text(html: &str) -> String {
    let script_style = Regex::new(r"(?is)<(?:script|style)[^>]*>.*?</(?:script|style)>").unwrap();
    let without_scripts = script_style.replace_all(html, " ");
    let tag_re = Regex::new(r"(?s)<[^>]+>").unwrap();
    let raw = tag_re.replace_all(&without_scripts, "\n");
    raw.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

/// 从公告正文或标题中提取最准确的开盘/上市/打新开始时间
fn extract_listing_time_from_text(text: &str, default_year: i32) -> ListingTimeInfo {
    let utc8 = FixedOffset::east_opt(8 * 3600).unwrap();
    let utc0 = FixedOffset::east_opt(0).unwrap();

    // 优先在包含“开盘 / 交易 / 上线 / 开始 / listing / spot trading”关键词的上下文中提取
    let keywords = [
        "现货交易",
        "开盘时间",
        "开放交易",
        "交易时间",
        "上线时间",
        "开始时间",
        "开启交易",
        "永续合约",
        "spot trading",
        "opens at",
        "starts at",
        "will open",
        "trading will",
    ];

    let mut candidate_windows: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        if keywords.iter().any(|k| lower.contains(k)) {
            candidate_windows.push(trimmed);
        }
    }

    // 1) 中文完整日期时间：2026年12月10日 下午 4:00 (UTC+8) / 2026 年 12 月 10 日 16:00
    let zh_full_re = Regex::new(
        r"(?i)(20\d{2})\s*年\s*(\d{1,2})\s*月\s*(\d{1,2})\s*日[^\d\n]{0,16}?(上午|下午|AM|PM)?\s*(\d{1,2})\s*[:：]\s*(\d{2})(?:\s*(AM|PM))?([^\n]{0,20})",
    )
    .unwrap();

    // 2) ISO/斜杠日期时间：2026-12-10 16:00 / 2026/12/10 16:00
    let iso_re = Regex::new(
        r"(?i)(20\d{2})[-/](\d{1,2})[-/](\d{1,2})[T\s]+(\d{1,2}):(\d{2})(?::\d{2})?([^\n]{0,20})",
    )
    .unwrap();

    // 3) 无年份中文日期：12月10日 下午 4:00 (UTC+8)
    let zh_short_re = Regex::new(
        r"(?i)(\d{1,2})\s*月\s*(\d{1,2})\s*日[^\d\n]{0,16}?(上午|下午|AM|PM)?\s*(\d{1,2})\s*[:：]\s*(\d{2})(?:\s*(AM|PM))?([^\n]{0,20})",
    )
    .unwrap();

    // 4) 英文日期时间：Dec 10, 2026, 8:00 AM UTC / December 10, 2026 at 08:00 UTC
    let en_re = Regex::new(
        r"(?i)(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]*\.?\s+(\d{1,2}),?\s+(20\d{2})[^\d\n]{0,16}?(\d{1,2}):(\d{2})\s*(AM|PM)?([^\n]{0,20})",
    )
    .unwrap();

    let parse_slice = |slice: &str| -> Option<ListingTimeInfo> {
        if let Some(c) = zh_full_re.captures(slice) {
            let y: i32 = c[1].parse().ok()?;
            let m: u32 = c[2].parse().ok()?;
            let d: u32 = c[3].parse().ok()?;
            let ampm = c.get(4).or_else(|| c.get(7)).map(|x| x.as_str());
            let mut h: u32 = c[5].parse().ok()?;
            let min: u32 = c[6].parse().ok()?;
            let tail = c.get(8).map(|x| x.as_str()).unwrap_or("");
            h = adjust_ampm(h, ampm);
            let tz = detect_tz(tail, utc8, utc0);
            return build_listing_info(y, m, d, h, min, tz, utc8);
        }

        if let Some(c) = iso_re.captures(slice) {
            let y: i32 = c[1].parse().ok()?;
            let m: u32 = c[2].parse().ok()?;
            let d: u32 = c[3].parse().ok()?;
            let h: u32 = c[4].parse().ok()?;
            let min: u32 = c[5].parse().ok()?;
            let tail = c.get(6).map(|x| x.as_str()).unwrap_or("");
            let tz = detect_tz(tail, utc8, utc0);
            return build_listing_info(y, m, d, h, min, tz, utc8);
        }

        if let Some(c) = zh_short_re.captures(slice) {
            let m: u32 = c[1].parse().ok()?;
            let d: u32 = c[2].parse().ok()?;
            let ampm = c.get(3).or_else(|| c.get(6)).map(|x| x.as_str());
            let mut h: u32 = c[4].parse().ok()?;
            let min: u32 = c[5].parse().ok()?;
            let tail = c.get(7).map(|x| x.as_str()).unwrap_or("");
            h = adjust_ampm(h, ampm);
            let tz = detect_tz(tail, utc8, utc0);
            return build_listing_info(default_year, m, d, h, min, tz, utc8);
        }

        if let Some(c) = en_re.captures(slice) {
            let m = parse_en_month(&c[1])?;
            let d: u32 = c[2].parse().ok()?;
            let y: i32 = c[3].parse().ok()?;
            let mut h: u32 = c[4].parse().ok()?;
            let min: u32 = c[5].parse().ok()?;
            let ampm = c.get(6).map(|x| x.as_str());
            let tail = c.get(7).map(|x| x.as_str()).unwrap_or("");
            h = adjust_ampm(h, ampm);
            let tz = if tail.to_uppercase().contains("UTC+8") || tail.to_uppercase().contains("HKT")
            {
                utc8
            } else {
                utc0
            };
            return build_listing_info(y, m, d, h, min, tz, utc8);
        }

        None
    };

    for win in &candidate_windows {
        if let Some(found) = parse_slice(win) {
            return found;
        }
    }

    ListingTimeInfo {
        listing_ts: None,
        listing_time_text: None,
    }
}

fn adjust_ampm(hour: u32, ampm: Option<&str>) -> u32 {
    match ampm.map(|s| s.to_uppercase()).as_deref() {
        Some("下午") | Some("PM") => {
            if hour < 12 {
                hour + 12
            } else {
                hour
            }
        }
        Some("上午") | Some("AM") => {
            if hour == 12 {
                0
            } else {
                hour
            }
        }
        _ => hour,
    }
}

fn detect_tz(tail: &str, utc8: FixedOffset, utc0: FixedOffset) -> FixedOffset {
    let upper = tail.to_uppercase();
    if upper.contains("UTC+8") || upper.contains("HKT") || upper.contains("CST") || upper.contains("北京") || upper.contains("香港") {
        utc8
    } else if upper.contains("UTC") || upper.contains("GMT") {
        utc0
    } else {
        utc8
    }
}

fn parse_en_month(m: &str) -> Option<u32> {
    match &m.to_lowercase()[..3] {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn build_listing_info(
    y: i32,
    m: u32,
    d: u32,
    h: u32,
    min: u32,
    source_tz: FixedOffset,
    display_tz: FixedOffset,
) -> Option<ListingTimeInfo> {
    let date = NaiveDate::from_ymd_opt(y, m, d)?;
    let dt_naive: NaiveDateTime = date.and_hms_opt(h.min(23), min.min(59), 0)?;
    let dt_src = source_tz.from_local_datetime(&dt_naive).single()?;
    let dt_disp = dt_src.with_timezone(&display_tz);
    Some(ListingTimeInfo {
        listing_ts: Some(dt_src.timestamp()),
        listing_time_text: Some(dt_disp.format("%Y-%m-%d %H:%M (UTC+8)").to_string()),
    })
}

fn parse_announcements_from_html(
    html: &str,
    category: Category,
    link_base: &str,
) -> Vec<Announcement> {
    let mut items = extract_from_embedded_json(html, category, link_base);
    if !items.is_empty() {
        return items;
    }
    items = extract_from_html_links(html, category, link_base);
    items
}

fn extract_from_embedded_json(
    html: &str,
    category: Category,
    link_base: &str,
) -> Vec<Announcement> {
    let script_re = Regex::new(
        r#"(?s)<script[^>]+id=["'](?:appState|__NEXT_DATA__)["'][^>]*>(.*?)</script>"#,
    )
    .ok();

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Some(re) = script_re {
        for caps in re.captures_iter(html) {
            if let Some(raw_json) = caps.get(1) {
                if let Ok(val) = serde_json::from_str::<Value>(raw_json.as_str().trim()) {
                    collect_articles_recursive(&val, category, link_base, &mut out, &mut seen);
                }
            }
        }
    }

    out
}

fn collect_articles_recursive(
    val: &Value,
    category: Category,
    link_base: &str,
    out: &mut Vec<Announcement>,
    seen: &mut HashSet<String>,
) {
    match val {
        Value::Array(arr) => {
            for v in arr {
                collect_articles_recursive(v, category, link_base, out, seen);
            }
        }
        Value::Object(map) => {
            let title = map
                .get("title")
                .or_else(|| map.get("articleTitle"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string());

            let slug_or_url = map
                .get("slug")
                .or_else(|| map.get("url"))
                .or_else(|| map.get("articleUrl"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string());

            if let (Some(title), Some(raw_link)) = (title, slug_or_url) {
                if title.chars().count() >= 6
                    && !raw_link.contains("/section/")
                    && !raw_link.starts_with('#')
                {
                    let (url, path) = normalize_help_url_and_path(&raw_link, link_base);
                    if url.contains("/help/") && seen.insert(url.clone()) {
                        let (published, published_ts) = extract_publish_time(map);
                        out.push(Announcement {
                            title,
                            url,
                            path,
                            published,
                            published_ts,
                            listing_ts: None,
                            listing_time_text: None,
                            category,
                            is_new: false,
                        });
                    }
                }
            }

            for v in map.values() {
                collect_articles_recursive(v, category, link_base, out, seen);
            }
        }
        _ => {}
    }
}

fn extract_publish_time(map: &serde_json::Map<String, Value>) -> (String, Option<i64>) {
    for key in ["publishDate", "publishTime", "pTime", "createdAt", "updatedAt"] {
        if let Some(v) = map.get(key) {
            if let Some(ms) = v.as_i64() {
                if let Some((s, secs)) = format_timestamp_ms(ms) {
                    return (s, Some(secs));
                }
            } else if let Some(s) = v.as_str() {
                let trimmed = s.trim();
                if let Ok(ms) = trimmed.parse::<i64>() {
                    if let Some((formatted, secs)) = format_timestamp_ms(ms) {
                        return (formatted, Some(secs));
                    }
                }
                if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
                    let utc8 = FixedOffset::east_opt(8 * 3600).unwrap();
                    return (
                        dt.with_timezone(&utc8).format("%Y-%m-%d %H:%M").to_string(),
                        Some(dt.timestamp()),
                    );
                }
                if !trimmed.is_empty() {
                    return (trimmed.to_string(), None);
                }
            }
        }
    }
    (String::new(), None)
}

fn format_timestamp_ms(ts: i64) -> Option<(String, i64)> {
    let millis = if ts > 10_000_000_000 { ts } else { ts * 1000 };
    let utc8 = FixedOffset::east_opt(8 * 3600)?;
    let dt = utc8.timestamp_millis_opt(millis).single()?;
    Some((dt.format("%Y-%m-%d %H:%M").to_string(), dt.timestamp()))
}

fn extract_from_html_links(html: &str, category: Category, link_base: &str) -> Vec<Announcement> {
    let link_re = match Regex::new(
        r#"(?s)<a[^>]+href=["']([^"']*/help/[^"']+)["'][^>]*>(.*?)</a>"#,
    ) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    let tag_re = Regex::new(r"(?s)<[^>]+>").unwrap();

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for caps in link_re.captures_iter(html) {
        let href = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if href.contains("/section/") || href.ends_with("/help") || href.ends_with("/help/") {
            continue;
        }
        let raw_inner = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let clean_text = tag_re.replace_all(raw_inner, " ");
        let title = clean_text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace("&amp;", "&")
            .replace("&quot;", "\"")
            .replace("&#39;", "'");

        let (clean_title, published, published_ts) = split_trailing_publish_date(&title);
        if clean_title.chars().count() < 6 {
            continue;
        }
        let (url, path) = normalize_help_url_and_path(href, link_base);
        if seen.insert(url.clone()) {
            out.push(Announcement {
                title: clean_title,
                url,
                path,
                published,
                published_ts,
                listing_ts: None,
                listing_time_text: None,
                category,
                is_new: false,
            });
        }
    }

    out
}

fn normalize_help_url_and_path(raw: &str, link_base: &str) -> (String, String) {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let path = raw
            .find("/help/")
            .map(|idx| {
                // 尽量保留 /zh-hans/help/... 前缀
                if let Some(zh_idx) = raw.find("/zh-hans/help/") {
                    raw[zh_idx..].to_string()
                } else {
                    raw[idx..].to_string()
                }
            })
            .unwrap_or_else(|| "/zh-hans/help/".to_string());
        (raw.to_string(), path)
    } else if raw.starts_with('/') {
        (format!("{link_base}{raw}"), raw.to_string())
    } else {
        let path = format!("/zh-hans/help/{raw}");
        (format!("{link_base}{path}"), path)
    }
}

fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut cur = err.source();
    while let Some(next) = cur {
        parts.push(next.to_string());
        cur = next.source();
    }
    parts.join(" -> ")
}

/// 从 HTML 链接文本末尾剥离 OKX 附加的发布日期（如 "2026年11月26日 发布于 2026年11月26日" 或 "Nov 26, 2026 Published on Nov 26, 2026"）
fn split_trailing_publish_date(raw_title: &str) -> (String, String, Option<i64>) {
    let utc8 = FixedOffset::east_opt(8 * 3600).unwrap();

    // 1. 中文格式：... 2026年11月26日 发布于 2026年11月26日  或  ... 发布于 2026年11月26日  或  ... 2026年11月26日
    let zh_re = Regex::new(
        r"(?s)\s*(?:(20\d{2})\s*年\s*(\d{1,2})\s*月\s*(\d{1,2})\s*日\s*)?(?:发布于\s*)?(20\d{2})\s*年\s*(\d{1,2})\s*月\s*(\d{1,2})\s*日\s*$",
    )
    .unwrap();
    if let Some(c) = zh_re.captures(raw_title) {
        let m = c.get(0).unwrap();
        let y: i32 = c[4].parse().unwrap_or(2026);
        let mo: u32 = c[5].parse().unwrap_or(1);
        let d: u32 = c[6].parse().unwrap_or(1);
        let clean = raw_title[..m.start()].trim().to_string();
        if let Some(date) = NaiveDate::from_ymd_opt(y, mo, d) {
            if let Some(dt) = date.and_hms_opt(12, 0, 0) {
                if let Some(local_dt) = utc8.from_local_datetime(&dt).single() {
                    return (
                        clean,
                        format!("{y:04}-{mo:02}-{d:02}"),
                        Some(local_dt.timestamp()),
                    );
                }
            }
        }
        return (clean, format!("{y:04}-{mo:02}-{d:02}"), None);
    }

    // 2. 英文格式：... Nov 26, 2026 Published on Nov 26, 2026
    let en_re = Regex::new(
        r"(?is)\s*(?:(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]*\.?\s+\d{1,2},?\s+20\d{2}\s*)?(?:Published\s+on\s+)?(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]*\.?\s+(\d{1,2}),?\s+(20\d{2})\s*$",
    )
    .unwrap();
    if let Some(c) = en_re.captures(raw_title) {
        let m = c.get(0).unwrap();
        let clean = raw_title[..m.start()].trim().to_string();
        if let (Some(mo), Ok(d), Ok(y)) = (
            parse_en_month(&c[1]),
            c[2].parse::<u32>(),
            c[3].parse::<i32>(),
        ) {
            if let Some(date) = NaiveDate::from_ymd_opt(y, mo, d) {
                if let Some(dt) = date.and_hms_opt(12, 0, 0) {
                    if let Some(local_dt) = utc8.from_local_datetime(&dt).single() {
                        return (
                            clean,
                            format!("{y:04}-{mo:02}-{d:02}"),
                            Some(local_dt.timestamp()),
                        );
                    }
                }
            }
        }
        return (clean, String::new(), None);
    }

    (raw_title.trim().to_string(), String::new(), None)
}

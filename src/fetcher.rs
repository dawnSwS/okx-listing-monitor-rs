use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use reqwest::blocking::Client;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, ACCEPT_LANGUAGE, CACHE_CONTROL, USER_AGENT,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const WORKER_ORIGIN: &str = "https://okx-relay.xkmcr.indevs.in";
const OKX_WEB_ORIGIN: &str = "https://www.okx.com";
const RELAY_HEADER_NAME: &str = "x-okx-relay-key";
const RELAY_HEADER_KEY: Option<&str> = option_env!("OKX_RELAY_KEY");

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
            Self::Days3 => "近3天",
            Self::Days7 => "近7天",
            Self::Days30 => "近30天",
            Self::All => "全部时间",
        }
    }

    pub fn max_age_secs(self) -> Option<i64> {
        match self {
            Self::Days3 => Some(3 * 86_400),
            Self::Days7 => Some(7 * 86_400),
            Self::Days30 => Some(30 * 86_400),
            Self::All => None,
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
            Self::All => "全部",
            Self::NewListings => "新币上线",
            Self::Jumpstart => "Jumpstart",
            Self::Latest => "最新公告",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::NewListings => "新币",
            Self::Jumpstart => "打新",
            Self::Latest => "最新",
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
    pub categories: Vec<Category>,
    pub is_new: bool,
}

impl Announcement {
    pub fn is_already_listed(&self, now_ts: i64) -> bool {
        self.listing_ts.is_some_and(|lts| lts <= now_ts)
    }

    pub fn countdown_secs(&self, now_ts: i64) -> Option<i64> {
        self.listing_ts
            .map(|lts| lts - now_ts)
            .filter(|&diff| diff > 0)
    }

    pub fn matches_category(&self, selected: Category) -> bool {
        selected == Category::All
            || self.category == selected
            || self.categories.contains(&selected)
    }
}

#[derive(Debug, Clone)]
pub struct FetchReport {
    pub items: Vec<Announcement>,
    pub detail_cache: HashMap<String, ListingTimeInfo>,
    pub geo_warning: Option<String>,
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

fn build_client() -> Result<Client, String> {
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

    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut tls_config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("初始化 TLS 协议版本失败: {e}"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    tls_config.alpn_protocols = vec![b"http/1.1".to_vec()];

    Client::builder()
        .use_preconfigured_tls(tls_config)
        .http1_only()
        .default_headers(headers)
        .timeout(Duration::from_secs(18))
        .connect_timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

fn fetch_via_worker(client: &Client, path: &str, ts: i64) -> Result<(String, bool), String> {
    let key = RELAY_HEADER_KEY
        .filter(|k| !k.is_empty())
        .ok_or_else(|| "APK 未内置 OKX_RELAY_KEY，无法通过 WAF 验证".to_string())?;

    let sep = if path.contains('?') { '&' } else { '?' };
    let req_url = format!("{WORKER_ORIGIN}{path}{sep}_t={ts}");
    let h_name = HeaderName::from_static(RELAY_HEADER_NAME);
    let h_val = HeaderValue::from_str(key).map_err(|e| format!("请求头格式无效: {e}"))?;

    let resp = client
        .get(&req_url)
        .header(h_name, h_val)
        .send()
        .map_err(|e| format!("网络请求失败: {}", format_error_chain(&e)))?;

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

pub fn fetch_all_announcements(
    mut detail_cache: HashMap<String, ListingTimeInfo>,
) -> FetchReport {
    let fetched_at = Local::now().format("%H:%M:%S").to_string();
    let client = match build_client() {
        Ok(c) => c,
        Err(e) => {
            return FetchReport {
                items: Vec::new(),
                detail_cache,
                geo_warning: None,
                errors: vec![e],
                fetched_at,
            };
        }
    };

    let mut all_items: Vec<Announcement> = Vec::new();
    let mut seen_index: HashMap<String, usize> = HashMap::new();
    let mut geo_warning = None;
    let mut errors = Vec::new();
    let ts = Local::now().timestamp_millis();

    for &(category, path) in TARGET_PATHS {
        match fetch_via_worker(&client, path, ts) {
            Ok((html, is_us_redirect)) => {
                if is_us_redirect {
                    geo_warning = Some(
                        "检测到中转出口被 OKX 分流至美国站 (/en-us/)，部分全球新币与 Jumpstart 公告可能受限。".to_string(),
                    );
                }
                let parsed = parse_announcements_from_html(&html, category);
                if parsed.is_empty() {
                    errors.push(format!(
                        "{}: 页面返回成功但未解析到公告条目",
                        category.label()
                    ));
                }
                for item in parsed {
                    let dedup_key = if !item.path.is_empty() {
                        item.path.trim_end_matches('/').to_lowercase()
                    } else {
                        item.title.trim().to_lowercase()
                    };
                    if let Some(&idx) = seen_index.get(&dedup_key) {
                        let existing = &mut all_items[idx];
                        if !existing.categories.contains(&item.category) {
                            existing.categories.push(item.category);
                        }
                        if existing.published.is_empty() && !item.published.is_empty() {
                            existing.published = item.published;
                        }
                        if existing.published_ts.is_none() && item.published_ts.is_some() {
                            existing.published_ts = item.published_ts;
                        }
                    } else {
                        let idx = all_items.len();
                        seen_index.insert(dedup_key, idx);
                        all_items.push(item);
                    }
                }
            }
            Err(err) => errors.push(format!("{}: {err}", category.label())),
        }
    }

    // 针对新币上线和 Jumpstart 公告（最多分析最新 12 篇未缓存正文）提取精确上市/开盘时间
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

        let ref_year = item
            .published_ts
            .and_then(|s| Utc.timestamp_opt(s, 0).single())
            .map_or_else(|| Local::now().year(), |dt| dt.year());

        let mut info = extract_listing_time_from_text(&item.title, ref_year);

        if info.listing_ts.is_none() && item.path.starts_with('/') {
            detail_fetched += 1;
            if let Ok((detail_html, _)) = fetch_via_worker(&client, &item.path, ts) {
                let plain = strip_html_to_text(&detail_html);
                info = extract_listing_time_from_text(&plain, ref_year);
            }
        }

        item.listing_ts = info.listing_ts;
        item.listing_time_text = info.listing_time_text.clone();
        detail_cache.insert(item.path.clone(), info);
    }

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

    FetchReport {
        items: all_items,
        detail_cache,
        geo_warning,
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

fn extract_listing_time_from_text(text: &str, default_year: i32) -> ListingTimeInfo {
    let utc8 = FixedOffset::east_opt(8 * 3600).unwrap();
    let utc0 = FixedOffset::east_opt(0).unwrap();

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

    let zh_full_re = Regex::new(
        r"(?i)(20\d{2})\s*年\s*(\d{1,2})\s*月\s*(\d{1,2})\s*日[^\d\n]{0,16}?(上午|下午|AM|PM)?\s*(\d{1,2})\s*[:：]\s*(\d{2})(?:\s*(AM|PM))?([^\n]{0,20})",
    )
    .unwrap();
    let iso_re = Regex::new(
        r"(?i)(20\d{2})[-/](\d{1,2})[-/](\d{1,2})[T\s]+(\d{1,2}):(\d{2})(?::\d{2})?([^\n]{0,20})",
    )
    .unwrap();
    let zh_short_re = Regex::new(
        r"(?i)(\d{1,2})\s*月\s*(\d{1,2})\s*日[^\d\n]{0,16}?(上午|下午|AM|PM)?\s*(\d{1,2})\s*[:：]\s*(\d{2})(?:\s*(AM|PM))?([^\n]{0,20})",
    )
    .unwrap();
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
            let tail = c.get(8).map_or("", |x| x.as_str());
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
            let tail = c.get(6).map_or("", |x| x.as_str());
            let tz = detect_tz(tail, utc8, utc0);
            return build_listing_info(y, m, d, h, min, tz, utc8);
        }

        if let Some(c) = zh_short_re.captures(slice) {
            let m: u32 = c[1].parse().ok()?;
            let d: u32 = c[2].parse().ok()?;
            let ampm = c.get(3).or_else(|| c.get(6)).map(|x| x.as_str());
            let mut h: u32 = c[4].parse().ok()?;
            let min: u32 = c[5].parse().ok()?;
            let tail = c.get(7).map_or("", |x| x.as_str());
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
            let tail = c.get(7).map_or("", |x| x.as_str());
            h = adjust_ampm(h, ampm);
            let tz = if tail.to_uppercase().contains("UTC+8")
                || tail.to_uppercase().contains("HKT")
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
    match ampm.map(str::to_uppercase).as_deref() {
        Some("下午" | "PM") => {
            if hour < 12 {
                hour + 12
            } else {
                hour
            }
        }
        Some("上午" | "AM") => {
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
    if upper.contains("UTC+8")
        || upper.contains("HKT")
        || upper.contains("CST")
        || upper.contains("北京")
        || upper.contains("香港")
    {
        utc8
    } else if upper.contains("UTC") || upper.contains("GMT") {
        utc0
    } else {
        utc8
    }
}

fn parse_en_month(m: &str) -> Option<u32> {
    match m.get(..3)?.to_lowercase().as_str() {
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

fn parse_announcements_from_html(html: &str, category: Category) -> Vec<Announcement> {
    let items = extract_from_embedded_json(html, category);
    if !items.is_empty() {
        return items;
    }
    extract_from_html_links(html, category)
}

fn extract_from_embedded_json(html: &str, category: Category) -> Vec<Announcement> {
    let script_re = Regex::new(
        r#"(?s)<script[^>]+id=["'](?:appState|__NEXT_DATA__)["'][^>]*>(.*?)</script>"#,
    )
    .ok();

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Some(re) = script_re {
        for caps in re.captures_iter(html) {
            if let Some(raw_json) = caps.get(1)
                && let Ok(val) = serde_json::from_str::<Value>(raw_json.as_str().trim())
            {
                collect_articles_recursive(&val, category, &mut out, &mut seen);
            }
        }
    }

    out
}

fn collect_articles_recursive(
    val: &Value,
    category: Category,
    out: &mut Vec<Announcement>,
    seen: &mut HashSet<String>,
) {
    match val {
        Value::Array(arr) => {
            for v in arr {
                collect_articles_recursive(v, category, out, seen);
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

            if let (Some(title), Some(raw_link)) = (title, slug_or_url)
                && title.chars().count() >= 6
                && !raw_link.contains("/section/")
                && !raw_link.starts_with('#')
            {
                let (url, path) = normalize_help_url_and_path(&raw_link);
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
                        categories: vec![category],
                        is_new: false,
                    });
                }
            }

            for v in map.values() {
                collect_articles_recursive(v, category, out, seen);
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
                if let Ok(ms) = trimmed.parse::<i64>()
                    && let Some((formatted, secs)) = format_timestamp_ms(ms)
                {
                    return (formatted, Some(secs));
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

fn extract_from_html_links(html: &str, category: Category) -> Vec<Announcement> {
    let Ok(link_re) = Regex::new(r#"(?s)<a[^>]+href=["']([^"']*/help/[^"']+)["'][^>]*>(.*?)</a>"#)
    else {
        return Vec::new();
    };
    let tag_re = Regex::new(r"(?s)<[^>]+>").unwrap();

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for caps in link_re.captures_iter(html) {
        let href = caps.get(1).map_or("", |m| m.as_str());
        if href.contains("/section/") || href.ends_with("/help") || href.ends_with("/help/") {
            continue;
        }
        let raw_inner = caps.get(2).map_or("", |m| m.as_str());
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
        let (url, path) = normalize_help_url_and_path(href);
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
                categories: vec![category],
                is_new: false,
            });
        }
    }

    out
}

fn split_trailing_publish_date(raw_title: &str) -> (String, String, Option<i64>) {
    let utc8 = FixedOffset::east_opt(8 * 3600).unwrap();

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
        if let Some(date) = NaiveDate::from_ymd_opt(y, mo, d)
            && let Some(dt) = date.and_hms_opt(12, 0, 0)
            && let Some(local_dt) = utc8.from_local_datetime(&dt).single()
        {
            return (
                clean,
                format!("{y:04}-{mo:02}-{d:02}"),
                Some(local_dt.timestamp()),
            );
        }
        return (clean, format!("{y:04}-{mo:02}-{d:02}"), None);
    }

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
        ) && let Some(date) = NaiveDate::from_ymd_opt(y, mo, d)
            && let Some(dt) = date.and_hms_opt(12, 0, 0)
            && let Some(local_dt) = utc8.from_local_datetime(&dt).single()
        {
            return (
                clean,
                format!("{y:04}-{mo:02}-{d:02}"),
                Some(local_dt.timestamp()),
            );
        }
        return (clean, String::new(), None);
    }

    (raw_title.trim().to_string(), String::new(), None)
}

fn normalize_help_url_and_path(raw: &str) -> (String, String) {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let path = raw
            .find("/help/")
            .map_or_else(
                || "/zh-hans/help/".to_string(),
                |idx| {
                    raw.find("/zh-hans/help/")
                        .map_or_else(|| raw[idx..].to_string(), |zh_idx| raw[zh_idx..].to_string())
                },
            );
        (raw.to_string(), path)
    } else if raw.starts_with('/') {
        (format!("{OKX_WEB_ORIGIN}{raw}"), raw.to_string())
    } else {
        let path = format!("/zh-hans/help/{raw}");
        (format!("{OKX_WEB_ORIGIN}{path}"), path)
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

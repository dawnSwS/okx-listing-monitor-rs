use chrono::{DateTime, Local, TimeZone};
use regex::Regex;
use reqwest::blocking::Client;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, ACCEPT_LANGUAGE, CACHE_CONTROL, USER_AGENT,
};
use serde_json::Value;
use std::collections::HashSet;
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
            Category::Jumpstart => "Jumpstart 打新",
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
pub struct Announcement {
    pub title: String,
    pub url: String,
    pub published: String,
    pub category: Category,
    pub is_new: bool,
}

#[derive(Debug, Clone)]
pub struct FetchReport {
    pub items: Vec<Announcement>,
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

fn build_client(timeout_secs: u64) -> Result<Client, String> {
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
        .default_headers(headers)
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

fn fetch_single_origin(
    client: &Client,
    origin: &str,
    path: &str,
    category: Category,
    ts: i64,
    with_relay_key: bool,
) -> Result<(Vec<Announcement>, bool), String> {
    let req_url = format!("{origin}{path}?_t={ts}");
    let mut req = client.get(&req_url);

    if with_relay_key {
        let key = RELAY_HEADER_KEY
            .filter(|k| !k.is_empty())
            .ok_or_else(|| "APK 未内置 OKX_RELAY_KEY，无法通过 WAF 验证".to_string())?;
        let h_name = HeaderName::from_static(RELAY_HEADER_NAME);
        let h_val = HeaderValue::from_str(key).map_err(|e| format!("请求头格式无效: {e}"))?;
        req = req.header(h_name, h_val);
    }

    let resp = req.send().map_err(|e| format!("网络请求失败: {e}"))?;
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

pub fn fetch_all_announcements(mode: RouteMode) -> FetchReport {
    let fetched_at = Local::now().format("%H:%M:%S").to_string();
    let mirror_client = match build_client(10) {
        Ok(c) => c,
        Err(e) => {
            return FetchReport {
                items: Vec::new(),
                geo_warning: None,
                route_summary: "初始化失败".to_string(),
                errors: vec![e],
                fetched_at,
            };
        }
    };
    let worker_client = match build_client(18) {
        Ok(c) => c,
        Err(e) => {
            return FetchReport {
                items: Vec::new(),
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
                        "检测到中转或当前出口被 OKX 分流至美国站 (/en-us/)，部分全球新币与 Jumpstart 公告可能受限。".to_string(),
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

    let route_summary = match (mirror_hits, worker_hits) {
        (m, 0) if m > 0 => format!("镜像站 ouchyi.support ({m}/3)"),
        (0, w) if w > 0 => format!("CF Workers 中转 ({w}/3)"),
        (m, w) if m > 0 && w > 0 => format!("镜像站({m}) + CF中转({w})"),
        _ => "全部线路失败".to_string(),
    };

    FetchReport {
        items: all_items,
        geo_warning,
        route_summary,
        errors,
        fetched_at,
    }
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
                    let url = normalize_help_url(&raw_link, link_base);
                    if url.contains("/help/") && seen.insert(url.clone()) {
                        let published = extract_publish_time(map);
                        out.push(Announcement {
                            title,
                            url,
                            published,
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

fn extract_publish_time(map: &serde_json::Map<String, Value>) -> String {
    for key in ["publishDate", "publishTime", "pTime", "createdAt", "updatedAt"] {
        if let Some(v) = map.get(key) {
            if let Some(ms) = v.as_i64() {
                if let Some(s) = format_timestamp_ms(ms) {
                    return s;
                }
            } else if let Some(s) = v.as_str() {
                let trimmed = s.trim();
                if let Ok(ms) = trimmed.parse::<i64>() {
                    if let Some(formatted) = format_timestamp_ms(ms) {
                        return formatted;
                    }
                }
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    String::new()
}

fn format_timestamp_ms(ts: i64) -> Option<String> {
    let millis = if ts > 10_000_000_000 { ts } else { ts * 1000 };
    let dt: DateTime<Local> = Local.timestamp_millis_opt(millis).single()?;
    Some(dt.format("%Y-%m-%d %H:%M").to_string())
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

        if title.chars().count() < 8 {
            continue;
        }
        let url = normalize_help_url(href, link_base);
        if seen.insert(url.clone()) {
            out.push(Announcement {
                title,
                url,
                published: String::new(),
                category,
                is_new: false,
            });
        }
    }

    out
}

fn normalize_help_url(raw: &str, link_base: &str) -> String {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else if raw.starts_with('/') {
        format!("{link_base}{raw}")
    } else {
        format!("{link_base}/zh-hans/help/{raw}")
    }
}

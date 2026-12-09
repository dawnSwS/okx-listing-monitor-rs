use chrono::{DateTime, Local, TimeZone};
use regex::Regex;
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, ACCEPT_LANGUAGE, CACHE_CONTROL, USER_AGENT};
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;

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
    pub errors: Vec<String>,
    pub fetched_at: String,
}

const TARGET_PAGES: &[(Category, &str)] = &[
    (
        Category::NewListings,
        "https://www.okx.com/zh-hans/help/section/announcements-new-listings",
    ),
    (
        Category::Jumpstart,
        "https://www.okx.com/zh-hans/help/section/announcements-jumpstart",
    ),
    (
        Category::Latest,
        "https://www.okx.com/zh-hans/help/section/announcements-latest-announcements",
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

    Client::builder()
        .default_headers(headers)
        .timeout(Duration::from_secs(18))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

pub fn fetch_all_announcements() -> FetchReport {
    let fetched_at = Local::now().format("%H:%M:%S").to_string();
    let client = match build_client() {
        Ok(c) => c,
        Err(e) => {
            return FetchReport {
                items: Vec::new(),
                geo_warning: None,
                errors: vec![e],
                fetched_at,
            };
        }
    };

    let mut all_items = Vec::new();
    let mut seen_urls = HashSet::new();
    let mut geo_warning = None;
    let mut errors = Vec::new();

    let ts = Local::now().timestamp_millis();

    for &(category, base_url) in TARGET_PAGES {
        let req_url = format!("{base_url}?_t={ts}");
        match client.get(&req_url).send() {
            Ok(resp) => {
                let final_url = resp.url().to_string();
                if final_url.contains("/en-us/") {
                    geo_warning = Some(
                        "检测到当前出口 IP 被 OKX 重定向至美国站 (/en-us/)，Jumpstart 与部分全球新币公告可能缺失，建议切换非受限代理节点。".to_string(),
                    );
                }
                let status = resp.status();
                if !status.is_success() {
                    errors.push(format!("{}: HTTP {}", category.label(), status.as_u16()));
                    continue;
                }
                match resp.text() {
                    Ok(html) => {
                        let parsed = parse_announcements_from_html(&html, category);
                        if parsed.is_empty() {
                            errors.push(format!(
                                "{}: 页面返回成功但未解析到公告条目（可能触发了风控或页面结构更新）",
                                category.label()
                            ));
                        }
                        for item in parsed {
                            let dedup_key = format!("{}|{}", item.category.short_tag(), item.url);
                            if seen_urls.insert(dedup_key) {
                                all_items.push(item);
                            }
                        }
                    }
                    Err(e) => errors.push(format!("{} 读取响应失败: {e}", category.label())),
                }
            }
            Err(e) => errors.push(format!("{} 请求失败: {e}", category.label())),
        }
    }

    FetchReport {
        items: all_items,
        geo_warning,
        errors,
        fetched_at,
    }
}

fn parse_announcements_from_html(html: &str, category: Category) -> Vec<Announcement> {
    // 策略 1：优先提取页面内嵌 SSR JSON（如 <script id="appState"> 或 __NEXT_DATA__）
    let mut items = extract_from_embedded_json(html, category);
    if !items.is_empty() {
        return items;
    }

    // 策略 2：兜底解析帮助中心文章链接 <a href=".../help/...">
    items = extract_from_html_links(html, category);
    items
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
            if let Some(raw_json) = caps.get(1) {
                if let Ok(val) = serde_json::from_str::<Value>(raw_json.as_str().trim()) {
                    collect_articles_recursive(&val, category, &mut out, &mut seen);
                }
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

            if let (Some(title), Some(raw_link)) = (title, slug_or_url) {
                if title.chars().count() >= 6
                    && !raw_link.contains("/section/")
                    && !raw_link.starts_with('#')
                {
                    let url = normalize_help_url(&raw_link);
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
                collect_articles_recursive(v, category, out, seen);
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

fn extract_from_html_links(html: &str, category: Category) -> Vec<Announcement> {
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
        let url = normalize_help_url(href);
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

fn normalize_help_url(raw: &str) -> String {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else if raw.starts_with('/') {
        format!("https://www.okx.com{raw}")
    } else {
        format!("https://www.okx.com/zh-hans/help/{raw}")
    }
}

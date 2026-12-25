//! Bing News engine — HTML tier first, RSS second. Mirrors
//! `feeds/bingnews_engine.py`.

use crate::rsnews::config::FetchConfig;
use crate::rsnews::html::Document;
use crate::rsnews::http::{Client, Request, Transport};
use crate::rsnews::model::Article;
use crate::rsnews::util::dates;
use crate::rsnews::util::url;

use super::common::{
    build_url, env_skip, finalize_pure, region_name, region_prefix, relative_date_iso,
    source_fallback, strip_html_truncate,
};
use super::rss;

const TIER: &str = "bing";
const HTML_ENDPOINT: &str = "https://www.bing.com/news/infinitescrollajax";
const RSS_ENDPOINT: &str = "https://www.bing.com/news/search";
const DEFAULT_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

const CATEGORY_TO_QUERY: &[(&str, &str)] = &[
    ("general", "breaking news today"),
    ("business", "business news today"),
    ("tech", "technology news today"),
    ("sports", "sports news today"),
    ("health", "health news today"),
    ("science", "science news today"),
    ("entertainment", "entertainment news today"),
];

fn category_query(config: &FetchConfig) -> String {
    let base = CATEGORY_TO_QUERY
        .iter()
        .find(|(key, _)| *key == config.category)
        .map(|(_, query)| *query)
        .unwrap_or("news today");
    match region_prefix(config.location.as_deref()) {
        Some(region) => format!("{region} {base}"),
        None => base.to_string(),
    }
}

fn qft(time_limit: &str) -> Option<&'static str> {
    match time_limit {
        "d" => Some(r#"interval="7""#),
        "w" => Some(r#"interval="8""#),
        "m" | "y" => Some(r#"interval="9""#),
        _ => None,
    }
}

pub fn fetch_raw<T: Transport>(client: &Client<T>, config: &FetchConfig) -> Vec<Article> {
    if env_skip("OPEN_NEWS_SKIP_BING_NEWS") {
        return Vec::new();
    }
    let results = fetch_via_html(client, config);
    if !results.is_empty() {
        return results;
    }
    fetch_via_rss(client, config)
}

fn fetch_via_html<T: Transport>(client: &Client<T>, config: &FetchConfig) -> Vec<Article> {
    let (country, lang) = region_name(config.location.as_deref());
    let query = category_query(config);
    let mut params: Vec<(&str, &str)> = vec![
        ("q", &query),
        ("InfiniteScroll", "1"),
        ("first", "1"),
        ("SFX", "1"),
        ("cc", &country),
        ("setlang", &lang),
    ];
    let qft_value;
    if let Some(qft) = qft(&config.discovery.time_limit) {
        qft_value = qft.to_string();
        params.push(("qft", &qft_value));
    }
    let url = build_url(HTML_ENDPOINT, &params);
    let cookie = format!(
        "_EDGE_CD=m={lang}-{country}&u={lang}-{country}; _EDGE_S=mkt={lang}-{country}&ui={lang}-{country}",
        lang = lang,
        country = country
    );
    let request = Request::get(url)
        .header("User-Agent", DEFAULT_UA)
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .header("Accept-Language", format!("{lang}-{},{};q=0.9", country.to_ascii_uppercase(), lang))
        .header("Referer", "https://www.bing.com/news")
        .header("Cookie", cookie);
    let Ok(response) = client.send(request) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    parse_html_results(&response.text(), config.discovery.max_results * 2, dates::now_unix())
}

pub fn parse_html_results(html_text: &str, limit: usize, now_unix: i64) -> Vec<Article> {
    if html_text.trim().is_empty() || limit == 0 {
        return Vec::new();
    }
    let doc = Document::parse_html(html_text);
    let mut results = Vec::new();
    for node in doc.by_class_contains(Some("div"), "newsitem") {
        let title = doc.attr(node, "data-title").unwrap_or("").trim().to_string();
        let raw_url = doc.attr(node, "url").unwrap_or("").trim().to_string();
        if title.is_empty() {
            continue;
        }
        let Some(real_url) = finalize_pure(&raw_url) else { continue };
        let mut source = doc.attr(node, "data-author").unwrap_or("").trim().to_string();
        let date_label = doc
            .descendants_by_tag(node, "span")
            .into_iter()
            .filter_map(|span| doc.attr(span, "aria-label"))
            .next()
            .unwrap_or("");
        let body: String = doc
            .descendants_by_tag(node, "div")
            .into_iter()
            .filter(|div| doc.attr(*div, "class") == Some("snippet"))
            .map(|div| doc.text_content(div))
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let body = crate::rsnews::util::text::take_chars(&body, 500);
        if source.is_empty() {
            source = source_fallback(&real_url);
        }
        let mut article = Article::new(title, real_url, source);
        article.published = relative_date_iso(date_label, now_unix);
        article.description = body;
        article.tier = TIER.into();
        article.aggregator = url::is_aggregator_source(&article.source);
        results.push(article);
        if results.len() >= limit {
            break;
        }
    }
    results
}

fn fetch_via_rss<T: Transport>(client: &Client<T>, config: &FetchConfig) -> Vec<Article> {
    let (country, lang) = region_name(config.location.as_deref());
    let query = category_query(config);
    let mkt = format!("{lang}-{}", country.to_ascii_uppercase());
    let mut params: Vec<(&str, &str)> =
        vec![("q", &query), ("format", "RSS"), ("mkt", &mkt)];
    let qft_value;
    if let Some(qft) = qft(&config.discovery.time_limit) {
        qft_value = qft.to_string();
        params.push(("qft", &qft_value));
    }
    let url = build_url(RSS_ENDPOINT, &params);
    let request = Request::get(url)
        .header("User-Agent", DEFAULT_UA)
        .header("Accept", "application/rss+xml, application/xml;q=0.9, */*;q=0.8");
    let Ok(response) = client.send(request) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    parse_rss_results(&response.text(), config.discovery.max_results * 2)
}

pub fn parse_rss_results(xml_text: &str, limit: usize) -> Vec<Article> {
    if xml_text.trim().is_empty() || limit == 0 {
        return Vec::new();
    }
    let feed = rss::parse_feed(xml_text);
    let mut results = Vec::new();
    for entry in feed.entries {
        if entry.title.trim().is_empty() {
            continue;
        }
        let Some(real_url) = finalize_pure(&entry.link) else { continue };
        let source = if entry.source.trim().is_empty() {
            source_fallback(&real_url)
        } else {
            entry.source.clone()
        };
        let published = dates::parse_datetime(&entry.published)
            .map(|dt| dt.to_iso_offset())
            .unwrap_or(entry.published.clone());
        let mut article = Article::new(entry.title, real_url, source);
        article.published = published;
        article.description = strip_html_truncate(&entry.description, 500);
        article.tier = TIER.into();
        article.aggregator = url::is_aggregator_source(&article.source);
        if !entry.author.is_empty() {
            article.authors = vec![entry.author];
        }
        results.push(article);
        if results.len() >= limit {
            break;
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bing_html() {
        let html = r#"<div class="newsitem" data-title="Big Story" url="https://pub.example/story" data-author="Wire">
            <span aria-label="2 hours ago"></span><div class="snippet">Some <span>snippet</span> text</div></div>
            <div class="newsitem" data-title="Hub" url="https://www.reuters.com/topic/x"></div>"#;
        let out = parse_html_results(html, 10, 1_700_000_000);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "Big Story");
        assert_eq!(out[0].source, "Wire");
        assert_eq!(out[0].description, "Some snippet text");
        assert_eq!(out[0].tier, "bing");
    }

    #[test]
    fn parses_bing_rss() {
        let xml = r#"<rss><channel><item><title>RSS Story</title><link>https://pub.example/a</link>
            <pubDate>Sat, 01 Aug 2026 10:00:00 GMT</pubDate><description>&lt;p&gt;Hi&lt;/p&gt;</description></item></channel></rss>"#;
        let out = parse_rss_results(xml, 10);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "RSS Story");
        assert!(out[0].published.contains("2026-08-01"));
    }
}

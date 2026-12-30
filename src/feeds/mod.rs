//! News acquisition: Google News feeds, direct RSS/Atom feeds, feed
//! discovery, and the Bing/Yahoo/DuckDuckGo engines behind the
//! `api::fetch` fallback chain. Every network call goes through a
//! `Transport` client so tests stay offline.

pub mod bing;
pub(crate) mod common;
pub mod duckduckgo;
pub mod gdelt;
pub mod google;
pub mod google_news;
pub mod opml;
pub mod rss;
pub mod sources;
pub mod yahoo;

use crate::error::Result;
use crate::http::{Client, Request, Transport};
use crate::model::Article;
use crate::util::url;
use crate::util::url::UrlExt as _;

pub use google::{fetch_feed_url, locale_params, search_feed_url, SearchOptions};
pub use google_news::resolve_url;

/// Fetch and parse a feed URL. Returns `None` on transport/HTTP failure.
pub fn fetch_feed<T: Transport>(client: &Client<T>, feed_url: &str) -> Option<rss::Feed> {
    let response = client.get(feed_url).ok()?;
    if !response.is_success() {
        return None;
    }
    Some(rss::parse_feed(&response.text()))
}

/// Parse RSS/Atom and return articles. When `resolve_google_urls` is true,
/// Google News redirect links are decoded to the publisher URL.
pub fn from_rss<T: Transport + Sync>(
    client: &Client<T>,
    feed_url: &str,
    limit: usize,
    resolve_google_urls: bool,
) -> Vec<Article> {
    let Some(feed) = fetch_feed(client, feed_url) else {
        return Vec::new();
    };
    from_feed(client, &feed, limit, resolve_google_urls, None)
}


/// Cache namespace for decoded Google News URLs (key: article link).
const GOOGLE_DECODE_CACHE_NS: &str = "google_decode";

/// Resolve Google News links in parallel (scoped threads, 16 at a
/// time), deduped. Decode is two network round-trips per article;
/// sequential resolution dominated live search latency, and repeat
/// decodes dominated reloads — successful decodes are cached in the
/// client's `FeedCache` (when one is attached) keyed by article link,
/// since a token's destination never changes. Failures are not
/// cached, so they retry next time. Order-independent (map lookup).
pub(crate) fn resolve_links_parallel<T: Transport + Sync>(
    client: &Client<T>,
    links: &[String],
) -> std::collections::HashMap<String, String> {
    let mut uniq: Vec<String> = Vec::new();
    for link in links {
        if google_news::is_google_news_link(link) && !uniq.contains(link) {
            uniq.push(link.clone());
        }
    }
    let mut map = std::collections::HashMap::new();
    let mut misses: Vec<String> = Vec::new();
    for link in &uniq {
        let cached = client
            .cache_get(GOOGLE_DECODE_CACHE_NS, link)
            .and_then(|value| value.as_str().map(str::to_string))
            .filter(|resolved| !resolved.is_empty());
        match cached {
            Some(resolved) => {
                map.insert(link.clone(), resolved);
            }
            None => misses.push(link.clone()),
        }
    }
    for chunk in misses.chunks(16) {
        let results: Vec<(String, String)> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|link| scope.spawn(|| (link.clone(), resolve_url(client, link))))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| {
                    let link = String::new();
                    (link.clone(), link)
                }))
                .filter(|(link, _)| !link.is_empty())
                .collect()
        });
        for (link, resolved) in results {
            if resolved != link {
                client.cache_store(
                    GOOGLE_DECODE_CACHE_NS,
                    &link,
                    serde_json::Value::String(resolved.clone()),
                );
            }
            map.insert(link, resolved);
        }
    }
    map
}

/// Same as [`from_rss`] but on an already-parsed feed.
pub fn from_feed<T: Transport + Sync>(
    _client: &Client<T>,
    feed: &rss::Feed,
    limit: usize,
    resolve_google_urls: bool,
    tier: Option<&str>,
) -> Vec<Article> {
    let mut articles = Vec::new();
    for entry in feed.entries.iter().take(limit) {
        if entry.link.trim().is_empty() {
            continue;
        }
        // Raw stage: embedded-token decode only (free). Online decode of
        // finalists happens in the api layer after filtering/clustering.
        let real_url = if resolve_google_urls {
            google_news::resolve_embedded(&entry.link)
        } else {
            entry.link.clone()
        };
        let source = if !entry.source.trim().is_empty() {
            entry.source.clone()
        } else if !feed.title.trim().is_empty() {
            feed.title.clone()
        } else {
            "Unknown RSS".to_string()
        };
        let description = crate::util::text::take_chars(
            crate::util::text::strip_tags(&entry.description).trim(),
            500,
        );
        let mut article = Article::new(
            if entry.title.is_empty() { "No title".to_string() } else { entry.title.clone() },
            real_url,
            source,
        );
        article.published = entry.published.clone();
        article.published_ts =
            crate::util::dates::parse_datetime(&article.published).map(|dt| dt.unix());
        article.description = description;
        if let Some(tier) = tier {
            article.tier = tier.to_string();
        }
        if !entry.author.is_empty() {
            article.authors = vec![entry.author.clone()];
        }
        let (top_image, images) = entry.image_fields();
        article.top_image = top_image;
        article.images = images;
        articles.push(article);
    }
    articles
}

/// Search Google News and decode redirect links.
pub fn from_google_news<T: Transport + Sync>(
    client: &Client<T>,
    query: &str,
    limit: usize,
) -> Vec<Article> {
    let encoded = url::quote_plus(query);
    let search_url = format!(
        "https://news.google.com/rss/search?q={encoded}&hl=en-US&gl=US&ceid=US:en"
    );
    let Some(feed) = fetch_feed(client, &search_url) else {
        return Vec::new();
    };
    let entries: Vec<rss::FeedEntry> = feed.entries.into_iter().take(limit).collect();
    let mut resolve = |link: &str| google_news::resolve_embedded(link);
    google::entries_to_articles(entries, limit, true, None, &mut resolve)
}

/// Keyword search scoped to a single domain, with a defensive host filter.
pub fn search_site<T: Transport + Sync>(
    client: &Client<T>,
    keyword: &str,
    domain: &str,
    limit: usize,
) -> Vec<Article> {
    let netloc = match url::parse(domain) {
        Some(parsed) if parsed.host_str().is_some_and(|h| !h.is_empty()) => parsed.netloc(),
        _ => domain.to_string(),
    };
    let netloc = netloc.replace("www.", "").trim_matches('/').to_string();
    let query = format!("{keyword} site:{netloc}");
    let results = from_google_news(client, &query, limit);
    results
        .into_iter()
        .filter(|article| {
            url::parse(&article.url)
                .map(|parsed| parsed.host_str().unwrap_or("").replace("www.", "").contains(&netloc))
                .unwrap_or(false)
        })
        .collect()
}

/// `search_raw`: Google News keyword search with full query options.
/// Returns up to `max_results * 2` raw entries normalized (before pipeline
/// filtering), mirroring `googlenews_engine.search_raw`.
pub fn search_raw<T: Transport + Sync>(
    client: &Client<T>,
    options: &SearchOptions,
    country: Option<&str>,
    language: Option<&str>,
    max_results: usize,
) -> Vec<Article> {
    let feed_url = search_feed_url(options, country, language);
    let Some(feed) = fetch_feed(client, &feed_url) else {
        return Vec::new();
    };
    let limit = max_results * 2;
    let entries: Vec<rss::FeedEntry> = feed.entries.into_iter().take(limit).collect();
    let mut resolve = |link: &str| google_news::resolve_embedded(link);
    google::entries_to_articles(entries, limit, true, Some("google"), &mut resolve)
}

/// `fetch_raw`: Google News category/location feed.
pub fn fetch_raw<T: Transport + Sync>(
    client: &Client<T>,
    category: &str,
    location: Option<&str>,
    max_results: usize,
) -> Vec<Article> {
    let feed_url = fetch_feed_url(category, location);
    let Some(feed) = fetch_feed(client, &feed_url) else {
        return Vec::new();
    };
    let limit = max_results * 2;
    let entries: Vec<rss::FeedEntry> = feed.entries.into_iter().take(limit).collect();
    let mut resolve = |link: &str| google_news::resolve_embedded(link);
    google::entries_to_articles(entries, limit, true, Some("google"), &mut resolve)
}

/// Find an RSS/Atom feed URL advertised on a website (mirrors
/// `feeds/rss_discovery.py`): `<link type=...>` first, then anchor hrefs
/// containing common feed path fragments.
pub fn discover_rss_feed<T: Transport>(
    client: &Client<T>,
    website_url: &str,
    timeout_secs: u64,
) -> Option<String> {
    let base = url::parse(website_url)?;
    let response = client
        .send(Request::get(website_url).timeout(timeout_secs))
        .ok()?;
    if !response.is_success() {
        return None;
    }
    let html = response.text();
    let doc = crate::html::Document::parse_html(&html);

    for link in doc.by_tag("link") {
        let link_type = doc.attr(link, "type").unwrap_or("");
        if link_type == "application/rss+xml" || link_type == "application/atom+xml" {
            if let Some(href) = doc.attr(link, "href") {
                if !href.trim().is_empty() {
                    return Some(url::join(&base, href.trim()));
                }
            }
        }
    }

    const FEED_KEYWORDS: &[&str] = &[
        "/feed", "/rss", "/atom", ".rss", ".atom", "feed.xml", "rss.xml",
    ];
    for a in doc.by_tag("a") {
        let Some(href) = doc.attr(a, "href") else { continue };
        let href = href.trim();
        if href.is_empty() {
            continue;
        }
        let path = match url::parse(href) {
            Some(parsed) => parsed.path().to_string(),
            None => href
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .to_string(),
        };
        let path = path.to_ascii_lowercase();
        if FEED_KEYWORDS.iter().any(|kw| path.contains(kw)) {
            return Some(url::join(&base, href));
        }
    }
    None
}

/// Convenience re-export used by tests and callers.
pub fn parse_feed(xml: &str) -> rss::Feed {
    rss::parse_feed(xml)
}

/// Resolve any Google News link or leave it unchanged.
pub fn clean_url<T: Transport>(client: &Client<T>, input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    if google_news::is_google_news_link(input) {
        resolve_url(client, input)
    } else {
        input.to_string()
    }
}

/// Helper for callers that want `Result` around a feed fetch.
pub fn try_fetch_feed<T: Transport>(client: &Client<T>, feed_url: &str) -> Result<rss::Feed> {
    let response = client.get(feed_url)?.error_for_status()?;
    Ok(rss::parse_feed(&response.text()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::mock::MockTransport;
    use crate::http::RetryPolicy;

    fn mock_client(mock: MockTransport) -> Client<MockTransport> {
        Client::new(mock).with_retry(RetryPolicy {
            max_attempts: 1,
            base_delay_ms: 0,
            max_delay_ms: 0,
        })
    }

    #[test]
    fn decode_cache_hit_skips_network() {
        use crate::cache::FeedCache as _;
        use std::sync::Arc;

        let link = "https://news.google.com/rss/articles/CBMiTOKEN?oc=5&hl=en-US&gl=US&ceid=US:en";
        let cache = Arc::new(crate::cache::InMemoryCache::new());
        cache.set(
            GOOGLE_DECODE_CACHE_NS,
            link,
            serde_json::json!("https://publisher.example/story"),
            None,
        );
        // No routes registered: any network attempt would come back
        // unresolved, so a publisher URL here proves the cache hit.
        let client = mock_client(MockTransport::new()).with_cache(cache);
        let map = resolve_links_parallel(&client, &[link.to_string()]);
        assert_eq!(
            map.get(link).map(String::as_str),
            Some("https://publisher.example/story")
        );
    }

    #[test]
    fn fetch_raw_strips_google_html_descriptions() {
        let feed = r##"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel><title>Top stories</title><link>https://news.google.com/</link>
<description>Top</description>
<item><title>Big story - Example Source</title>
<link>https://news.google.com/rss/articles/CBMiTOKEN?oc=5</link>
<description><![CDATA[<ol><li><a href="https://news.google.com/rss/articles/CBMiTOKEN?oc=5" target="_blank">Big story title</a>&nbsp;&nbsp;<font color="#6f6f6f">Example Source</font></li><li><a href="https://news.google.com/rss/articles/CBMiOTHER?oc=5" target="_blank">Second title</a>&nbsp;<font color="#6f6f6f">Other Source</font></li></ol>]]></description>
<source>Example Source</source></item>
</channel></rss>"##;
        let url = fetch_feed_url("general", None);
        let mock = MockTransport::new();
        mock.on_get(&url, 200, feed);
        let client = mock_client(mock);
        let articles = fetch_raw(&client, "general", None, 10);
        assert_eq!(articles.len(), 1);
        assert_eq!(
            articles[0].description,
            "Big story title Example Source Second title Other Source"
        );
    }

    const FEED_XML: &str = r#"<?xml version="1.0"?>
<rss version="2.0"><channel><title>Daily Example</title>
<item><title>One</title><link>https://example.com/1</link>
<pubDate>Wed, 02 Oct 2002 13:00:00 GMT</pubDate>
<description>&lt;p&gt;Hello &lt;b&gt;world&lt;/b&gt;&lt;/p&gt;</description></item>
<item><title>Two</title><link>https://example.com/2</link>
<description>Second</description><source>Other Source</source></item>
</channel></rss>"#;

    #[test]
    fn from_rss_fetches_parses_and_strips_html() {
        let mock = MockTransport::new();
        mock.on_get("https://example.com/feed", 200, FEED_XML);
        let client = mock_client(mock);
        let articles = from_rss(&client, "https://example.com/feed", 10, true);
        assert_eq!(articles.len(), 2);
        assert_eq!(articles[0].title, "One");
        assert_eq!(articles[0].source, "Daily Example");
        assert_eq!(articles[0].description, "Hello world");
        assert_eq!(articles[0].published, "Wed, 02 Oct 2002 13:00:00 GMT");
        assert_eq!(articles[0].published_ts, Some(1_033_563_600));
        // feed-rs does not expose RSS <source>; falls back to feed title.
        assert_eq!(articles[1].source, "Daily Example");
        assert_eq!(articles[1].description, "Second");
    }

    #[test]
    fn from_rss_populates_article_images_from_media_and_enclosure() {
        let feed = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/">
<channel><title>Daily Example</title>
<item><title>Media story</title><link>https://example.com/media</link>
<pubDate>Wed, 02 Oct 2002 13:00:00 GMT</pubDate>
<description>Media body</description>
<media:content url="https://cdn.example.com/media.jpg" type="image/jpeg"/>
<media:thumbnail url="https://cdn.example.com/media-thumb.jpg"/>
</item>
<item><title>Enclosure story</title><link>https://example.com/enclosure</link>
<description>Enclosure body</description>
<enclosure url="https://cdn.example.com/enclosure.jpg" type="image/jpeg" length="42"/>
</item>
</channel></rss>"#;
        let mock = MockTransport::new();
        mock.on_get("https://example.com/feed", 200, feed);
        let client = mock_client(mock);
        let articles = from_rss(&client, "https://example.com/feed", 10, true);
        assert_eq!(articles.len(), 2);
        assert_eq!(
            articles[0].top_image.as_deref(),
            Some("https://cdn.example.com/media.jpg")
        );
        assert_eq!(
            articles[0].images,
            vec![
                "https://cdn.example.com/media.jpg",
                "https://cdn.example.com/media-thumb.jpg"
            ]
        );
        assert_eq!(
            articles[0].to_json()["top_image"],
            serde_json::json!("https://cdn.example.com/media.jpg")
        );
        assert_eq!(
            articles[1].top_image.as_deref(),
            Some("https://cdn.example.com/enclosure.jpg")
        );
        assert_eq!(articles[1].images, vec!["https://cdn.example.com/enclosure.jpg"]);
        // Existing fallbacks are unchanged.
        assert_eq!(articles[0].source, "Daily Example");
        assert_eq!(articles[0].published, "Wed, 02 Oct 2002 13:00:00 GMT");
        assert_eq!(articles[0].description, "Media body");
    }

    #[test]
    fn from_rss_respects_limit_and_failures() {
        let mock = MockTransport::new();
        mock.on_get("https://example.com/feed", 200, FEED_XML);
        let client = mock_client(mock);
        let articles = from_rss(&client, "https://example.com/feed", 1, true);
        assert_eq!(articles.len(), 1);
        let client2 = mock_client(MockTransport::new());
        assert!(from_rss(&client2, "https://missing/feed", 10, true).is_empty());
    }

    #[test]
    fn from_rss_resolves_google_news_links() {
        // Build a token whose base64 decodes to a plaintext URL.
        let payload = b"https://publisher.example/article";
        let token = b64(payload);
        let feed = format!(
            r#"<rss><channel><title>G</title><item><title>Story - Pub</title>
            <link>https://news.google.com/articles/{token}</link></item></channel></rss>"#
        );
        let mock = MockTransport::new();
        mock.on_get("https://feed.example/rss", 200, &feed);
        let client = mock_client(mock);
        let articles = from_rss(&client, "https://feed.example/rss", 10, true);
        assert_eq!(articles.len(), 1);
        assert_eq!(articles[0].url, "https://publisher.example/article");
        // Resolution happened offline: only the feed request was made.
        assert_eq!(client.transport().request_count(), 1);

        // With resolution off, the redirect URL is kept as-is.
        let mock2 = MockTransport::new();
        mock2.on_get("https://feed.example/rss", 200, &feed);
        let client2 = mock_client(mock2);
        let raw = from_rss(&client2, "https://feed.example/rss", 10, false);
        assert!(raw[0].url.starts_with("https://news.google.com/articles/"));
    }

    fn b64(bytes: &[u8]) -> String {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        URL_SAFE_NO_PAD.encode(bytes)
    }

    #[test]
    fn search_raw_hits_expected_url_and_maps_entries() {
        let payload = b"https://dest.example/news/1";
        let token = b64(payload);
        let feed = format!(
            r#"<rss><channel><title>Google News</title>
            <item><title>Big news - Dest</title>
            <link>https://news.google.com/rss/articles/{token}</link>
            <pubDate>Sat, 01 Aug 2026 10:00:00 GMT</pubDate>
            <description>Summary text</description>
            <source>Dest</source></item></channel></rss>"#
        );
        let opts = SearchOptions::new("big news").mode("all");
        let feed_url = search_feed_url(&opts, None, None);
        let mock = MockTransport::new();
        mock.on_get(&feed_url, 200, &feed);
        let client = mock_client(mock);
        let articles = search_raw(&client, &opts, None, None, 5);
        assert_eq!(articles.len(), 1);
        assert_eq!(articles[0].url, "https://dest.example/news/1");
        assert_eq!(articles[0].source, "Dest");
        assert_eq!(articles[0].tier, "google");
        assert_eq!(articles[0].published, "Sat, 01 Aug 2026 10:00:00 GMT");
    }

    #[test]
    fn fetch_raw_uses_category_url() {
        let feed = r#"<rss><channel><title>Tech</title><item><title>T</title>
            <link>https://example.com/tech-stuff</link></item></channel></rss>"#;
        let url = fetch_feed_url("tech", None);
        let mock = MockTransport::new();
        mock.on_get(&url, 200, feed);
        let client = mock_client(mock);
        let articles = fetch_raw(&client, "tech", None, 5);
        assert_eq!(articles.len(), 1);
        assert_eq!(articles[0].source, "Example");
    }

    #[test]
    fn from_google_news_builds_simple_search_url() {
        let feed = r#"<rss><channel><title>Google News</title><item><title>Hi</title>
            <link>https://example.com/hi</link></item></channel></rss>"#;
        let url = "https://news.google.com/rss/search?q=india+budget&hl=en-US&gl=US&ceid=US:en";
        let mock = MockTransport::new();
        mock.on_get(url, 200, feed);
        let client = mock_client(mock);
        let articles = from_google_news(&client, "india budget", 10);
        assert_eq!(articles.len(), 1);
        assert_eq!(articles[0].url, "https://example.com/hi");
    }

    #[test]
    fn search_site_filters_to_requested_domain() {
        let feed = r#"<rss><channel><title>G</title>
            <item><title>A</title><link>https://www.example.com/1</link></item>
            <item><title>B</title><link>https://other.com/2</link></item>
            </channel></rss>"#;
        let url = "https://news.google.com/rss/search?q=budget+site%3Aexample.com&hl=en-US&gl=US&ceid=US:en";
        let mock = MockTransport::new();
        mock.on_get(url, 200, feed);
        let client = mock_client(mock);
        let articles = search_site(&client, "budget", "https://www.example.com/", 10);
        assert_eq!(articles.len(), 1);
        assert_eq!(articles[0].url, "https://www.example.com/1");
    }

    #[test]
    fn discover_rss_prefers_link_tag_then_anchor() {
        let html = r#"<html><head>
            <link rel="alternate" type="application/rss+xml" href="/feeds/main.xml">
            </head><body><a href="/rss.xml">RSS</a></body></html>"#;
        let mock = MockTransport::new();
        mock.on_get("https://example.com/", 200, html);
        let client = mock_client(mock);
        assert_eq!(
            discover_rss_feed(&client, "https://example.com/", 10).as_deref(),
            Some("https://example.com/feeds/main.xml")
        );

        let html2 = r#"<html><body><a href="/about">About</a>
            <a href="/latest/rss.xml">Feed</a></body></html>"#;
        let mock2 = MockTransport::new();
        mock2.on_get("https://example.com/", 200, html2);
        let client2 = mock_client(mock2);
        assert_eq!(
            discover_rss_feed(&client2, "https://example.com/", 10).as_deref(),
            Some("https://example.com/latest/rss.xml")
        );

        let mock3 = MockTransport::new();
        mock3.on_get("https://example.com/", 200, "<html><body>nothing</body></html>");
        let client3 = mock_client(mock3);
        assert_eq!(discover_rss_feed(&client3, "https://example.com/", 10), None);
    }

    #[test]
    fn clean_url_handles_non_google_and_empty() {
        let client = mock_client(MockTransport::new());
        assert_eq!(clean_url(&client, ""), "");
        assert_eq!(clean_url(&client, "https://a.com/x"), "https://a.com/x");
    }
}

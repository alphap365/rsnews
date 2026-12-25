//! Same-domain breadth-first crawler — mirrors `fetch/crawler.py`
//! (plain-HTTP tier; the Playwright JS tier was cut in Phase 5).
//! Seeds can come from sitemap discovery (`discover_sitemap_entries`).
//!
//! Sequential by design in this sync port: pages are fetched one at a
//! time with article-shaped URLs prioritized in the frontier. Articles
//! are extracted pages whose text clears `min_text_length`.

use std::collections::{HashMap, HashSet};

use crate::rsnews::extract::ArticleExtractor;
use crate::rsnews::fetch::article::article_from_extracted;
use crate::rsnews::html::Document;
use crate::rsnews::http::{Client, Request, Transport};
use crate::rsnews::model::Article;
use crate::rsnews::process::dedupe::normalize_url;
use crate::rsnews::util::url;
use crate::rsnews::util::url::UrlExt as _;

#[derive(Clone, Debug, Default)]
pub struct CrawlStats {
    pub pages_fetched: usize,
    pub articles_found: usize,
    pub robots_blocked: usize,
    pub errors: usize,
}

#[derive(Clone, Debug)]
pub struct CrawlOptions {
    pub max_pages: Option<usize>,
    pub max_depth: Option<usize>,
    pub min_text_length: usize,
    pub same_domain_only: bool,
    pub obey_robots: bool,
    pub timeout_secs: u64,
}

impl Default for CrawlOptions {
    fn default() -> Self {
        CrawlOptions {
            max_pages: None,
            max_depth: None,
            min_text_length: 200,
            same_domain_only: true,
            obey_robots: true,
            timeout_secs: 10,
        }
    }
}

impl CrawlOptions {
    fn budgets(&self) -> (usize, usize) {
        // Python JS-tier budgets (15/1) dropped with the js flag.
        match (self.max_pages, self.max_depth) {
            (Some(pages), Some(depth)) => (pages, depth),
            (Some(pages), None) => (pages, 2),
            (None, Some(depth)) => (40, depth),
            (None, None) => (40, 2),
        }
    }
}

const NON_ARTICLE_SEGMENTS: &[&str] = &[
    "tag", "tags", "category", "categories", "author", "authors", "search", "login", "signin",
    "signup", "register", "subscribe", "account", "cart", "checkout", "about", "contact",
    "privacy", "terms", "sitemap", "rss", "feed",
];

const NON_ARTICLE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "svg", "webp", "css", "js", "ico", "pdf", "zip", "mp4", "mp3",
    "xml", "json",
];

fn prefilter(url: &str) -> bool {
    let Some(parsed) = url::parse(url) else { return false };
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return false;
    }
    let path = parsed.path();
    let first_segment = path.trim_start_matches('/').split('/').next().unwrap_or("");
    if NON_ARTICLE_SEGMENTS.contains(&first_segment.to_ascii_lowercase().as_str()) {
        return false;
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() >= 2
        && segments[segments.len() - 2] == "page"
        && segments[segments.len() - 1].chars().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    if let Some(ext) = path.rsplit('.').next().filter(|_| path.contains('.')) {
        if NON_ARTICLE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
            return false;
        }
    }
    true
}

fn looks_like_article(url: &str) -> bool {
    let Some(parsed) = url::parse(url) else { return false };
    let path = parsed.path();
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    // /YYYY/MM/DD/
    if segments.len() >= 3
        && segments[0].len() == 4
        && segments[0].chars().all(|c| c.is_ascii_digit())
        && (1..=2).contains(&segments[1].len())
        && segments[1].chars().all(|c| c.is_ascii_digit())
        && (1..=2).contains(&segments[2].len())
        && segments[2].chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    // /YYYY-MM-DD-…
    if segments.first().is_some_and(|seg| {
        let b = seg.as_bytes();
        b.len() >= 11
            && b[..4].iter().all(|c| c.is_ascii_digit())
            && b[4] == b'-'
            && b[5..7].iter().all(|c| c.is_ascii_digit())
            && b[7] == b'-'
            && b[8..10].iter().all(|c| c.is_ascii_digit())
            && b[10] == b'-'
    }) {
        return true;
    }
    // 4+ hyphenated words in a segment, or a long numeric CMS id.
    for seg in &segments {
        let hyphen_words = seg.split('-').filter(|w| !w.is_empty()).count();
        if hyphen_words >= 4 {
            return true;
        }
        if seg.chars().take_while(|c| c.is_ascii_digit()).count() >= 5
            && seg.chars().take(5).all(|c| c.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

// ---- robots.txt (minimal subset of RobotFileParser semantics) ----

#[derive(Default)]
struct Robots {
    groups: Vec<(Vec<String>, Vec<(bool, String)>)>, // (agents, (allow, path))
}

impl Robots {
    fn parse(text: &str) -> Robots {
        let mut robots = Robots::default();
        let mut agents: Vec<String> = Vec::new();
        let mut rules: Vec<(bool, String)> = Vec::new();
        let flush = |agents: &mut Vec<String>, rules: &mut Vec<(bool, String)>, robots: &mut Robots| {
            if !agents.is_empty() {
                robots.groups.push((std::mem::take(agents), std::mem::take(rules)));
            }
        };
        for raw_line in text.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once(':') else { continue };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim().to_string());
            match key.as_str() {
                "user-agent" => {
                    if !rules.is_empty() {
                        flush(&mut agents, &mut rules, &mut robots);
                    }
                    agents.push(value.to_ascii_lowercase());
                }
                "allow" => rules.push((true, value)),
                "disallow" => {
                    if !value.is_empty() {
                        rules.push((false, value));
                    }
                }
                _ => {}
            }
        }
        flush(&mut agents, &mut rules, &mut robots);
        robots
    }

    fn allowed(&self, user_agent: &str, path_and_query: &str) -> bool {
        let ua = user_agent.to_ascii_lowercase();
        let product = ua.split(['/', ' ']).next().unwrap_or("");
        let mut best: Option<(usize, bool)> = None;
        for (agents, rules) in &self.groups {
            let matches = agents.iter().any(|a| a == "*" || (!product.is_empty() && a == product));
            if !matches {
                continue;
            }
            for (allow, pattern) in rules {
                if path_and_query.starts_with(pattern.as_str()) {
                    let len = pattern.len();
                    match best {
                        Some((best_len, _)) if best_len > len => {}
                        Some((best_len, _)) if best_len == len => {
                            // Tie: allow wins (RobotFileParser semantics).
                            best = Some((len, true));
                        }
                        _ => best = Some((len, *allow)),
                    }
                }
            }
        }
        best.is_none_or(|(_, allow)| allow)
    }
}

struct RobotsCache<T: Transport> {
    parsers: HashMap<String, Option<Robots>>,
    user_agent: String,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Transport> RobotsCache<T> {
    fn allowed(&mut self, client: &Client<T>, url: &str) -> bool {
        let Some(parsed) = url::parse(url) else { return false };
        let origin = format!("{}://{}", parsed.scheme(), parsed.netloc());
        if !self.parsers.contains_key(&origin) {
            let robots_url = format!("{origin}/robots.txt");
            let fetched = client
                .send(Request::get(&robots_url).timeout(8))
                .ok()
                .filter(|resp| resp.status < 400)
                .map(|resp| Robots::parse(&resp.text()));
            self.parsers.insert(origin.clone(), fetched);
        }
        match self.parsers.get(&origin).and_then(|o| o.as_ref()) {
            None => true,
            Some(robots) => {
                let path = match parsed.query() {
                    Some(q) => format!("{}?{q}", parsed.path()),
                    None => parsed.path().to_string(),
                };
                robots.allowed(&self.user_agent, &path)
            }
        }
    }
}

fn extract_links(html: &str, base_url: &str) -> Vec<String> {
    let doc = Document::parse_html(html);
    let Some(base) = url::parse(base_url) else { return Vec::new() };
    let mut links = Vec::new();
    for a in doc.by_tag("a") {
        let Some(href) = doc.attr(a, "href") else { continue };
        let href = href.trim();
        if href.is_empty() || href.starts_with('#') {
            continue;
        }
        if let Some(scheme) = href.split(':').next().filter(|_| href.contains(':')) {
            if matches!(scheme.to_ascii_lowercase().as_str(), "mailto" | "tel" | "javascript" | "ftp") {
                continue;
            }
        }
        links.push(url::join(&base, href));
    }
    links
}


#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SitemapEntry {
    pub url: String,
    pub lastmod: String,
    /// True when this loc came from a <sitemap> index entry.
    pub is_index: bool,
}

/// Parse a sitemap or sitemap-index document (tolerant tag-soup parse;
/// loc/lastmod are unknown elements html5ever preserves).
pub fn parse_sitemap(xml: &str) -> Vec<SitemapEntry> {
    if xml.trim().is_empty() {
        return Vec::new();
    }
    let doc = Document::parse_html(xml);
    let mut entries = Vec::new();
    for id in doc.iter() {
        let Some(tag) = doc.tag(id) else { continue };
        if tag != "url" && tag != "sitemap" {
            continue;
        }
        let loc = doc
            .descendants_by_tag(id, "loc")
            .into_iter()
            .next()
            .map(|loc_id| doc.text_content(loc_id).trim().to_string())
            .unwrap_or_default();
        if loc.is_empty() {
            continue;
        }
        let lastmod = doc
            .descendants_by_tag(id, "lastmod")
            .into_iter()
            .next()
            .map(|lm_id| doc.text_content(lm_id).trim().to_string())
            .unwrap_or_default();
        entries.push(SitemapEntry { url: loc, lastmod, is_index: tag == "sitemap" });
    }
    entries
}

/// Discover article URLs from a site sitemap: robots.txt `Sitemap:`
/// lines first, else /sitemap.xml; sitemap-index children are followed
/// one level. Filtered (prefilter + same host as `base_url`), deduped,
/// newest lastmod first. `limit == 0` means unlimited.
pub fn discover_sitemap_entries<T: Transport>(
    client: &Client<T>,
    base_url: &str,
    limit: usize,
) -> Vec<SitemapEntry> {
    let Some(base) = url::parse(base_url) else { return Vec::new() };
    let origin = format!("{}://{}", base.scheme(), base.netloc());
    let mut sitemap_urls: Vec<String> = Vec::new();
    if let Ok(resp) = client.send(Request::get(format!("{origin}/robots.txt")).timeout(8)) {
        if resp.is_success() {
            for line in resp.text().lines() {
                let line = line.trim();
                if line.len() > 8 && line[..8].eq_ignore_ascii_case("sitemap:") {
                    let value = line[8..].trim().to_string();
                    if !value.is_empty() {
                        sitemap_urls.push(value);
                    }
                }
            }
        }
    }
    if sitemap_urls.is_empty() {
        sitemap_urls.push(format!("{origin}/sitemap.xml"));
    }
    let fetch_entries = |url: &str| -> Vec<SitemapEntry> {
        match client.send(Request::get(url).timeout(10)) {
            Ok(resp) if resp.is_success() => parse_sitemap(&resp.text()),
            _ => Vec::new(),
        }
    };
    let mut entries: Vec<SitemapEntry> = Vec::new();
    for sitemap_url in &sitemap_urls {
        for entry in fetch_entries(sitemap_url) {
            if entry.is_index {
                entries.extend(fetch_entries(&entry.url).into_iter().filter(|e| !e.is_index));
            } else {
                entries.push(entry);
            }
        }
    }
    let base_netloc = base.netloc();
    entries.retain(|e| {
        prefilter(&e.url)
            && url::parse(&e.url).map(|u| u.netloc()) == Some(base_netloc.clone())
    });
    entries.sort_by_key(|e| {
        std::cmp::Reverse(
            crate::rsnews::util::dates::parse_datetime(&e.lastmod)
                .map(|dt| dt.unix())
                .unwrap_or(i64::MIN),
        )
    });
    let mut seen: HashSet<String> = HashSet::new();
    entries.retain(|e| seen.insert(normalize_url(&e.url)));
    if limit > 0 {
        entries.truncate(limit);
    }
    entries
}

/// Crawl `start_url` breadth-first, returning extracted articles.
pub fn crawl_site<T: Transport>(
    client: &Client<T>,
    start_url: &str,
    options: &CrawlOptions,
) -> Vec<Article> {
    crawl_site_with_stats(client, start_url, options).0
}

pub fn crawl_site_with_stats<T: Transport>(
    client: &Client<T>,
    start_url: &str,
    options: &CrawlOptions,
) -> (Vec<Article>, CrawlStats) {
    crawl_many_with_stats(client, &[start_url.to_string()], options)
}

/// Crawl from multiple seed URLs (e.g. sitemap entries), breadth-first.
pub fn crawl_many_with_stats<T: Transport>(
    client: &Client<T>,
    seeds: &[String],
    options: &CrawlOptions,
) -> (Vec<Article>, CrawlStats) {
    let (max_pages, max_depth) = options.budgets();
    let mut stats = CrawlStats::default();
    let start_domain = seeds
        .first()
        .and_then(|seed| url::parse(seed))
        .map(|u| u.netloc())
        .unwrap_or_default();
    let mut robots_cache = RobotsCache::<T> {
        parsers: HashMap::new(),
        user_agent: crate::rsnews::util::user_agents::DEFAULT_USER_AGENT.to_string(),
        _marker: std::marker::PhantomData,
    };
    let extractor = ArticleExtractor::new();
    let mut seen: HashSet<String> = seeds.iter().map(|seed| normalize_url(seed)).collect();
    let mut frontier: Vec<(String, usize)> = seeds.iter().map(|seed| (seed.clone(), 0)).collect();
    let mut articles: Vec<Article> = Vec::new();

    while !frontier.is_empty() && stats.pages_fetched < max_pages {
        frontier.sort_by_key(|(url, _)| !looks_like_article(url));
        let (url, depth) = frontier.remove(0);
        if !prefilter(&url) {
            continue;
        }
        if options.obey_robots && !robots_cache.allowed(client, &url) {
            stats.robots_blocked += 1;
            continue;
        }
        let response = match client.send(Request::get(&url).timeout(options.timeout_secs)) {
            Ok(resp) if resp.is_success() => resp,
            _ => {
                stats.errors += 1;
                continue;
            }
        };
        if let Some(content_type) = response.header("content-type") {
            if !content_type.to_ascii_lowercase().contains("text/html") {
                continue;
            }
        }
        let html = response.text();
        stats.pages_fetched += 1;
        let links = extract_links(&html, &url);
        let extracted = extractor.extract(&html, Some(&url));
        if extracted.text.chars().count() >= options.min_text_length {
            articles.push(article_from_extracted(&url, &extracted));
        }
        if depth < max_depth {
            for link in links {
                if options.same_domain_only {
                    let link_domain = url::parse(&link).map(|u| u.netloc()).unwrap_or_default();
                    if link_domain != start_domain {
                        continue;
                    }
                }
                let key = normalize_url(&link);
                if seen.insert(key) {
                    frontier.push((link, depth + 1));
                }
            }
        }
    }
    stats.articles_found = articles.len();
    (articles, stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::http::mock::MockTransport;
    use crate::rsnews::http::RetryPolicy;

    fn client(mock: MockTransport) -> Client<MockTransport> {
        Client::new(mock).with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 })
    }

    fn page(title: &str, body: &str, links: &str) -> String {
        format!(
            "<html><head><title>{title}</title></head><body><article><h1>{title}</h1><p>{body}</p></article>{links}</body></html>"
        )
    }

    const LONG: &str = "The city council approved the annual budget on Tuesday after a long debate that \
        stretched into the evening, and officials said the plan would fund schools and hospitals.";

    #[test]
    fn prefilter_and_hints() {
        assert!(prefilter("https://a.com/news/story-2026"));
        assert!(!prefilter("https://a.com/tag/politics"));
        assert!(!prefilter("https://a.com/image.jpg"));
        assert!(!prefilter("ftp://a.com/story"));
        assert!(looks_like_article("https://a.com/2026/08/01/story"));
        assert!(looks_like_article("https://a.com/one-two-three-four"));
    }

    #[test]
    fn robots_longest_match_wins() {
        let robots = Robots::parse("User-agent: *\nDisallow: /news/\nAllow: /news/public/\n");
        assert!(!robots.allowed("Mozilla/5.0", "/news/story"));
        assert!(robots.allowed("Mozilla/5.0", "/news/public/story"));
        assert!(robots.allowed("Mozilla/5.0", "/other/page"));
    }

    #[test]
    fn crawls_same_domain_articles() {
        let mock = MockTransport::new();
        let html_headers = || vec![("Content-Type".to_string(), "text/html".to_string())];
        mock.on_get_with_headers(
            "https://a.com/",
            200,
            &page("Home", "Welcome", "<a href=\"/news/big-story-today-2026\">Story</a><a href=\"https://ext.com/x\">Ext</a><a href=\"/tag/politics\">Tag</a>"),
            html_headers(),
        );
        mock.on_get_with_headers(
            "https://a.com/news/big-story-today-2026",
            200,
            &page("Big Story", LONG, ""),
            html_headers(),
        );
        mock.on_get_with_headers("https://a.com/robots.txt", 404, "nope", html_headers());
        let opts = CrawlOptions { max_pages: Some(5), max_depth: Some(1), min_text_length: 50, ..Default::default() };
        let (articles, stats) = crawl_site_with_stats(&client(mock), "https://a.com/", &opts);
        assert_eq!(articles.len(), 1);
        assert_eq!(articles[0].url, "https://a.com/news/big-story-today-2026");
        assert!(stats.pages_fetched >= 1);
    }

    #[test]
    fn parses_sitemap_entries() {
        let xml = r#"<?xml version="1.0"?><urlset>
            <url><loc>https://a.com/news/one-two-three-four</loc><lastmod>2026-08-01</lastmod></url>
            <url><loc>https://a.com/news/older-story-here-today</loc></url>
        </urlset>"#;
        let entries = parse_sitemap(xml);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].lastmod, "2026-08-01");
        assert!(!entries[0].is_index);
    }

    #[test]
    fn discovers_sitemap_newest_first_same_domain() {
        let mock = MockTransport::new();
        mock.on_get("https://a.com/robots.txt", 404, "nope");
        mock.on_get(
            "https://a.com/sitemap.xml",
            200,
            r#"<urlset>
              <url><loc>https://a.com/news/old-story-one-two-three</loc><lastmod>2025-01-01</lastmod></url>
              <url><loc>https://a.com/news/new-story-one-two-three</loc><lastmod>2026-08-01</lastmod></url>
              <url><loc>https://other.com/news/foreign-story-x-y-z</loc><lastmod>2026-09-01</lastmod></url>
              <url><loc>https://a.com/tag/politics</loc><lastmod>2026-09-01</lastmod></url>
            </urlset>"#,
        );
        let entries = discover_sitemap_entries(&client(mock), "https://a.com/", 0);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].url.contains("new-story"));
    }
}

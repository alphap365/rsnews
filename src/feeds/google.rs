//! Google News URL construction and entry normalization.
//!
//! Mirrors `feeds/googlenews_engine.py`: same query grammar (`any`/`all`/
//! `exact_phrase`, `-exclude`, `after:`/`before:`, `when:`), same locale
//! parameters, and the same source-name fallbacks.

use crate::model::Article;
use crate::util::dates;
use crate::util::text::{strip_tags, take_chars};
use crate::util::url;
use crate::util::url::UrlExt as _;

/// Query knobs matching the Python `SearchConfig` fields that affect URLs.
#[derive(Clone, Debug)]
pub struct SearchOptions {
    pub query: String,
    /// `"any"` (default), `"all"`, or `"exact_phrase"`.
    pub query_mode: String,
    pub exclude_terms: Vec<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    /// `"d"`, `"w"`, or `"m"`.
    pub time_limit: String,
}

impl SearchOptions {
    pub fn new(query: impl Into<String>) -> Self {
        SearchOptions {
            query: query.into(),
            query_mode: "any".to_string(),
            exclude_terms: Vec::new(),
            start_date: None,
            end_date: None,
            time_limit: "d".to_string(),
        }
    }

    pub fn mode(mut self, mode: impl Into<String>) -> Self {
        self.query_mode = mode.into();
        self
    }

    pub fn exclude(mut self, terms: &[&str]) -> Self {
        self.exclude_terms = terms.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn date_range(mut self, start: Option<&str>, end: Option<&str>) -> Self {
        self.start_date = start.map(str::to_string);
        self.end_date = end.map(str::to_string);
        self
    }

    pub fn time_limit(mut self, limit: impl Into<String>) -> Self {
        self.time_limit = limit.into();
        self
    }
}

const TIME_LIMIT_TO_GNEWS: &[(&str, &str)] = &[("d", "1d"), ("w", "7d"), ("m", "30d")];

const GNEWS_TOPICS: &[(&str, &str)] = &[
    ("business", "BUSINESS"),
    ("tech", "TECHNOLOGY"),
    ("sports", "SPORTS"),
    ("health", "HEALTH"),
    ("science", "SCIENCE"),
    ("entertainment", "ENTERTAINMENT"),
];

const REGION_NAMES: &[(&str, &str)] = &[
    ("in", "India"),
    ("us", "US"),
    ("gb", "UK"),
    ("uk", "UK"),
    ("au", "Australia"),
    ("ca", "Canada"),
    ("nz", "New Zealand"),
    ("pk", "Pakistan"),
    ("bd", "Bangladesh"),
    ("lk", "Sri Lanka"),
];

/// `hl=<lang>-<GL>&gl=<GL>&ceid=<GL>%3A<lang>`.
pub fn locale_params(country: Option<&str>, language: Option<&str>) -> String {
    let gl = country.unwrap_or("US").to_ascii_uppercase();
    let lang = language.unwrap_or("en").to_ascii_lowercase();
    let hl = format!("{lang}-{gl}");
    let ceid = url::percent_encode(&format!("{gl}:{lang}"), "");
    format!("hl={hl}&gl={gl}&ceid={ceid}")
}

/// `'in' -> India/en`)
pub fn region_name(location: Option<&str>) -> String {
    let Some(location) = location else { return String::new() };
    if location.is_empty() || location == "wt-wt" {
        return String::new();
    }
    let prefix = location.to_ascii_lowercase();
    let prefix = prefix.split('-').next().unwrap_or("");
    if let Some((_, name)) = REGION_NAMES.iter().find(|(k, _)| *k == prefix) {
        return (*name).to_string();
    }
    location.to_ascii_uppercase()
}

/// `location` is a ddg-style region code like `"in"` or `"in-hi"`.
pub fn locale_from_location(location: Option<&str>) -> String {
    let Some(location) = location else {
        return locale_params(None, None);
    };
    let lower = location.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "wt-wt" {
        return locale_params(None, None);
    }
    let mut parts = lower.split('-');
    let country = parts.next().unwrap_or("us");
    let lang = parts.next().unwrap_or("en");
    locale_params(Some(country), Some(lang))
}

/// Split a query string the way `re.findall(r'"[^"]+"|\S+', query)` does.
fn query_tokens(query: &str) -> Vec<String> {
    let chars: Vec<char> = query.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        if chars[i] == '"' {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == '"') {
                let end = i + 1 + rel;
                out.push(chars[i..=end].iter().collect());
                i = end + 1;
                continue;
            }
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        out.push(chars[start..i].iter().collect());
    }
    out
}

fn quote_if_needed(term: &str) -> String {
    let cleaned: String = term
        .trim()
        .trim_matches('"')
        .chars()
        .filter(|c| *c != '"')
        .collect();
    if cleaned.chars().any(char::is_whitespace) {
        format!("\"{cleaned}\"")
    } else {
        cleaned
    }
}

/// Add one day to a `YYYY-MM-DD` (or datetime-prefixed) string.
fn next_day(date_str: &str) -> Option<String> {
    let dt = dates::parse_iso(date_str.trim())?;
    let next = dates::DateTime::from_unix(dt.unix() - dt.offset_seconds() as i64 + 86_400);
    Some(next.to_iso_utc()[..10].to_string())
}

/// Build the Google News `q=` value from search options.
pub fn build_search_query(options: &SearchOptions) -> String {
    let tokens = query_tokens(&options.query);
    let mut query = match options.query_mode.as_str() {
        "exact_phrase" => {
            let cleaned: String = options.query.chars().filter(|c| *c != '"').collect();
            format!("\"{}\"", cleaned.trim())
        }
        "all" => tokens.join(" "),
        _ => {
            if tokens.len() <= 1 {
                tokens.join(" ")
            } else {
                format!("({})", tokens.join(" OR "))
            }
        }
    };

    for term in &options.exclude_terms {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            continue;
        }
        query.push_str(" -");
        query.push_str(&quote_if_needed(term));
    }

    if options.start_date.is_some() || options.end_date.is_some() {
        if let Some(start) = &options.start_date {
            query.push_str(&format!(" after:{start}"));
        }
        if let Some(end) = &options.end_date {
            if let Some(day_after) = next_day(end) {
                query.push_str(&format!(" before:{day_after}"));
            }
        }
    } else if let Some((_, when)) = TIME_LIMIT_TO_GNEWS
        .iter()
        .find(|(k, _)| *k == options.time_limit.as_str())
    {
        query.push_str(&format!(" when:{when}"));
    }
    query
}

pub fn search_feed_url(
    options: &SearchOptions,
    country: Option<&str>,
    language: Option<&str>,
) -> String {
    let query = build_search_query(options);
    format!(
        "https://news.google.com/rss/search?q={}&{}",
        url::quote_plus(&query),
        locale_params(country, language)
    )
}

/// Category/topic/location feed URL used by `fetch()`.
pub fn fetch_feed_url(category: &str, location: Option<&str>) -> String {
    let category = category.trim().to_ascii_lowercase();
    let location_raw = location.unwrap_or("").trim().to_ascii_lowercase();
    let locale = locale_from_location(if location_raw.is_empty() { None } else { Some(&location_raw) });
    let topic = GNEWS_TOPICS
        .iter()
        .find(|(k, _)| *k == category)
        .map(|(_, v)| *v);
    let has_location = !location_raw.is_empty() && location_raw != "wt-wt";

    match (topic, has_location) {
        (Some(_), true) => {
            let region = region_name(Some(&location_raw));
            let query = format!("{region} {category} news");
            format!(
                "https://news.google.com/rss/search?q={}&{}",
                url::quote_plus(&query),
                locale
            )
        }
        (Some(topic), false) => format!(
            "https://news.google.com/rss/headlines/section/topic/{topic}?{locale}"
        ),
        (None, _) => format!("https://news.google.com/rss?{locale}"),
    }
}

/// Source fallback chain from the Python engines: explicit source, then the
/// trailing `" - Source"` chunk of the title, then the URL host's first label.
pub fn source_from_title_or_url(source: &str, title: &str, link: &str) -> String {
    let trimmed = source.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Some((_, tail)) = title.rsplit_once(" - ") {
        if !tail.trim().is_empty() {
            return tail.trim().to_string();
        }
    }
    if let Some(parsed) = url::parse(link) {
        let host = parsed.bare_domain();
        let first = host.split('.').next().unwrap_or("");
        if !first.is_empty() {
            let mut chars = first.chars();
            if let Some(c) = chars.next() {
                return format!("{}{}", c.to_uppercase(), chars.as_str());
            }
        }
    }
    String::new()
}

/// Convert parsed feed entries into articles, optionally stripping HTML from
/// descriptions. Used by both the Google News engine and direct RSS feeds.
pub fn entries_to_articles(
    entries: Vec<crate::feeds::rss::FeedEntry>,
    limit: usize,
    strip_html_descriptions: bool,
    tier: Option<&str>,
    resolve: &mut dyn FnMut(&str) -> String,
) -> Vec<Article> {
    let mut articles = Vec::new();
    for entry in entries.into_iter().take(limit) {
        if entry.link.trim().is_empty() {
            continue;
        }
        let real_url = resolve(&entry.link);
        let source = source_from_title_or_url(&entry.source, &entry.title, &real_url);
        let mut description = entry.description.clone();
        if strip_html_descriptions {
            // Google wraps descriptions in HTML lists/links; keep the
            // plain text with whitespace collapsed to single spaces.
            // Block-level closes become spaces first, or adjacent
            // headlines jam together once the tags are gone.
            let spaced = description
                .replace("</li>", " ")
                .replace("</p>", " ")
                .replace("<br>", " ")
                .replace("<br/>", " ");
            description = strip_tags(&spaced)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
        }
        let description = take_chars(description.trim(), 500);
        let (top_image, images) = entry.image_fields();
        let mut article = Article::new(
            if entry.title.is_empty() { "No title".to_string() } else { entry.title },
            real_url,
            if source.is_empty() { "Google News".to_string() } else { source },
        );
        article.published = entry.published;
        article.published_ts =
            crate::util::dates::parse_datetime(&article.published).map(|dt| dt.unix());
        article.description = description;
        if let Some(tier) = tier {
            article.tier = tier.to_string();
        }
        if !entry.author.is_empty() {
            article.authors = vec![entry.author];
        }
        article.top_image = top_image;
        article.images = images;
        articles.push(article);
    }
    articles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_modes() {
        let any = SearchOptions::new("climate change");
        assert_eq!(build_search_query(&any), "(climate OR change) when:1d");

        let all = SearchOptions::new("climate change").mode("all");
        assert_eq!(build_search_query(&all), "climate change when:1d");

        let exact = SearchOptions::new("climate change").mode("exact_phrase");
        assert_eq!(build_search_query(&exact), "\"climate change\" when:1d");

        let single = SearchOptions::new("climate");
        assert_eq!(build_search_query(&single), "climate when:1d");
    }

    #[test]
    fn quoted_terms_stay_grouped() {
        let opts = SearchOptions::new("\"new delhi\" flood").mode("any");
        assert_eq!(build_search_query(&opts), "(\"new delhi\" OR flood) when:1d");
    }

    #[test]
    fn exclude_terms_are_negated() {
        let opts = SearchOptions::new("election").mode("all").exclude(&["fake news", "spam"]);
        assert_eq!(build_search_query(&opts), "election -\"fake news\" -spam when:1d");
    }

    #[test]
    fn date_range_overrides_time_limit() {
        let opts = SearchOptions::new("budget")
            .mode("all")
            .date_range(Some("2026-08-01"), Some("2026-08-31"));
        assert_eq!(
            build_search_query(&opts),
            "budget after:2026-08-01 before:2026-09-01"
        );
        let start_only = SearchOptions::new("budget")
            .mode("all")
            .date_range(Some("2026-08-01"), None);
        assert_eq!(build_search_query(&start_only), "budget after:2026-08-01");
        let end_only = SearchOptions::new("budget")
            .mode("all")
            .date_range(None, Some("2026-12-31"));
        assert_eq!(build_search_query(&end_only), "budget before:2027-01-01");
    }

    #[test]
    fn month_and_year_rollover() {
        assert_eq!(next_day("2026-01-31").as_deref(), Some("2026-02-01"));
        assert_eq!(next_day("2026-12-31").as_deref(), Some("2027-01-01"));
        assert_eq!(next_day("2024-02-28").as_deref(), Some("2024-02-29"));
        assert_eq!(next_day("2026-08-01T10:00:00Z").as_deref(), Some("2026-08-02"));
        assert_eq!(next_day("nonsense"), None);
    }

    #[test]
    fn locale_params_match_python_urlencoding() {
        assert_eq!(locale_params(None, None), "hl=en-US&gl=US&ceid=US%3Aen");
        assert_eq!(locale_params(Some("in"), Some("hi")), "hl=hi-IN&gl=IN&ceid=IN%3Ahi");
        assert_eq!(locale_from_location(None), "hl=en-US&gl=US&ceid=US%3Aen");
        assert_eq!(locale_from_location(Some("in")), "hl=en-IN&gl=IN&ceid=IN%3Aen");
        assert_eq!(locale_from_location(Some("in-hi")), "hl=hi-IN&gl=IN&ceid=IN%3Ahi");
        assert_eq!(locale_from_location(Some("wt-wt")), "hl=en-US&gl=US&ceid=US%3Aen");
    }

    #[test]
    fn search_feed_url_encodes_query() {
        let opts = SearchOptions::new("india budget");
        let url = search_feed_url(&opts, Some("in"), Some("en"));
        assert_eq!(
            url,
            "https://news.google.com/rss/search?q=%28india+OR+budget%29+when%3A1d&hl=en-IN&gl=IN&ceid=IN%3Aen"
        );
    }

    #[test]
    fn fetch_urls_for_topics_and_locations() {
        assert_eq!(
            fetch_feed_url("general", None),
            "https://news.google.com/rss?hl=en-US&gl=US&ceid=US%3Aen"
        );
        assert_eq!(
            fetch_feed_url("tech", None),
            "https://news.google.com/rss/headlines/section/topic/TECHNOLOGY?hl=en-US&gl=US&ceid=US%3Aen"
        );
        assert_eq!(
            fetch_feed_url("Business", Some("in")),
            "https://news.google.com/rss/search?q=India+business+news&hl=en-IN&gl=IN&ceid=IN%3Aen"
        );
        assert_eq!(
            fetch_feed_url("sports", Some("in-hi")),
            "https://news.google.com/rss/search?q=India+sports+news&hl=hi-IN&gl=IN&ceid=IN%3Ahi"
        );
    }

    #[test]
    fn source_fallbacks() {
        assert_eq!(source_from_title_or_url("Reuters", "X", "https://x"), "Reuters");
        assert_eq!(
            source_from_title_or_url("", "Big story - The Hindu", "https://thehindu.com/a"),
            "The Hindu"
        );
        assert_eq!(
            source_from_title_or_url("", "Title only", "https://www.bbc.co.uk/news/x"),
            "Bbc"
        );
        assert_eq!(source_from_title_or_url("", "Title", "garbage"), "");
    }

    #[test]
    fn entries_normalization_strips_html_and_truncates() {
        use crate::feeds::rss::FeedEntry;
        let entry = FeedEntry {
            title: "Story - CNN".into(),
            link: "https://news.google.com/rss/articles/abc".into(),
            description: format!("<p>{}</p>", "x".repeat(600)),
            published: "2026-08-01T10:00:00Z".into(),
            source: String::new(),
            author: String::new(),
            top_image: Some("https://cdn.example.com/story.jpg".into()),
            images: vec!["https://cdn.example.com/story.jpg".into()],
        };
        let mut resolve = |link: &str| link.replace("news.google.com/rss/articles/abc", "cnn.com/story");
        let out = entries_to_articles(vec![entry], 10, true, Some("google"), &mut resolve);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].url, "https://cnn.com/story");
        assert_eq!(out[0].source, "CNN");
        assert_eq!(out[0].description.chars().count(), 500);
        assert!(!out[0].description.contains('<'));
        assert_eq!(out[0].tier, "google");
        assert_eq!(out[0].top_image.as_deref(), Some("https://cdn.example.com/story.jpg"));
        assert_eq!(out[0].images, vec!["https://cdn.example.com/story.jpg"]);
    }
}

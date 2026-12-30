//! Article extraction: JSON-LD, microdata, OpenGraph, and DOM
//! heuristics behind one coordinator, plus aggregator-aware source
//! resolution.
//!
//! Mirrors `core/extractor.py` and `core/strategies.py`: strategies run in
//! order (`json_ld` → `microdata` → `open_graph` → `heuristic`), each
//! filling only the fields still missing. Extracted text gets a final
//! trafilatura-style duplicate-paragraph cleanup.

mod common;
mod heuristic;
mod jsonld;
mod microdata;
mod og;
pub mod rules;
pub mod source;

use crate::html::Document;
use serde_json::Value;
use crate::util::dates::{self, DateTime};

pub use rules::{extract_with_rules, extract_with_rules_file, SiteRule, SiteRules};
pub use source::{domain, is_aggregator_domain, resolve_source, SourceInfo};

/// Fully extracted article, matching the dict returned by
/// `ArticleExtractor.extract()` in the Python implementation.
#[derive(Clone, Debug, Default)]
pub struct ExtractedArticle {
    pub title: String,
    pub authors: Vec<String>,
    pub publish_date: Option<DateTime>,
    pub category: String,
    pub text: String,
    pub top_image: Option<String>,
    pub images: Vec<String>,
    pub videos: Vec<String>,
    pub source: String,
    pub description: String,
    pub canonical: String,
    pub meta_description: String,
    pub site_name: String,
    pub keywords: Vec<String>,
    pub language: String,
    pub source_is_aggregator: bool,
    pub source_resolved: bool,
    /// Deterministic field → strategy name map (BTreeMap order in JSON).
    pub field_sources: Vec<(String, String)>,
}

impl ExtractedArticle {
    /// ISO-8601 publication timestamp when one was found.
    pub fn publish_date_iso(&self) -> Option<String> {
        self.publish_date.as_ref().map(|dt| dt.to_iso_offset())
    }

    /// Python-shaped JSON object (`extract_article()` return value).
    pub fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("title".into(), self.title.clone().into());
        obj.insert(
            "authors".into(),
            Value::Array(self.authors.iter().map(|s| Value::String(s.clone())).collect()),
        );
        obj.insert(
            "publish_date".into(),
            match self.publish_date_iso() {
                Some(s) => Value::String(s),
                None => Value::Null,
            },
        );
        obj.insert("category".into(), self.category.clone().into());
        obj.insert("text".into(), self.text.clone().into());
        obj.insert(
            "top_image".into(),
            match &self.top_image {
                Some(s) => Value::String(s.clone()),
                None => Value::Null,
            },
        );
        obj.insert(
            "images".into(),
            Value::Array(self.images.iter().map(|s| Value::String(s.clone())).collect()),
        );
        obj.insert(
            "videos".into(),
            Value::Array(self.videos.iter().map(|s| Value::String(s.clone())).collect()),
        );
        obj.insert("source".into(), self.source.clone().into());
        obj.insert("description".into(), self.description.clone().into());

        let mut meta = serde_json::Map::new();
        meta.insert("canonical".into(), self.canonical.clone().into());
        meta.insert("description".into(), self.meta_description.clone().into());
        meta.insert("site_name".into(), self.site_name.clone().into());
        meta.insert(
            "keywords".into(),
            Value::Array(self.keywords.iter().map(|s| Value::String(s.clone())).collect()),
        );
        meta.insert("language".into(), self.language.clone().into());
        meta.insert("source_is_aggregator".into(), self.source_is_aggregator.into());
        meta.insert("source_resolved".into(), self.source_resolved.into());
        obj.insert("meta".into(), Value::Object(meta));

        let mut field_sources = serde_json::Map::new();
        let mut sorted = self.field_sources.clone();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        for (field, strategy) in sorted {
            field_sources.insert(field, strategy.into());
        }
        obj.insert("_field_sources".into(), Value::Object(field_sources));
        Value::Object(obj)
    }
}

/// Strip a leading UTF-8 BOM and XML declaration, mirroring `_parse_html`.
fn clean_markup(html: &str) -> &str {
    let cleaned = html.strip_prefix('\u{feff}').unwrap_or(html);
    let trimmed = cleaned.trim_start();
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("<?xml") {
        if let Some(end) = trimmed.find("?>") {
            return &trimmed[end + 2..];
        }
    }
    html.strip_prefix('\u{feff}').unwrap_or(html)
}

/// Runs the default strategy chain in order.
#[derive(Clone, Debug, Default)]
pub struct ArticleExtractor;

impl ArticleExtractor {
    pub fn new() -> Self {
        ArticleExtractor
    }

    /// Extract with the current wall-clock time.
    pub fn extract(&self, html: &str, url: Option<&str>) -> ExtractedArticle {
        self.extract_at(html, url, dates::now_unix())
    }

    /// Extract with an explicit "now" for deterministic date validation.
    pub fn extract_at(&self, html: &str, url: Option<&str>, now_unix: i64) -> ExtractedArticle {
        let doc = Document::parse_html(clean_markup(html));
        let url = url.filter(|u| !u.is_empty());

        let json_ld = jsonld::parse_json_ld(&doc);

        let mut needed: common::Needed = common::ALL_FIELDS.iter().copied().collect();
        let mut collected = common::Collected::default();
        let mut sources: Vec<(String, String)> = Vec::new();

        // 1. JSON-LD
        let partial = jsonld::extract(&doc, &json_ld, url, &needed, now_unix);
        collected.merge(partial, &mut needed, &mut sources, "json_ld");

        // 2. Schema.org microdata (CMS templates without JSON-LD)
        if !needed.is_empty() {
            let partial = microdata::extract(&doc, url, &needed, now_unix);
            collected.merge(partial, &mut needed, &mut sources, "microdata");
        }

        // 3. OpenGraph / Twitter / meta tags
        if !needed.is_empty() {
            let partial = og::extract(&doc, url, &needed, now_unix);
            collected.merge(partial, &mut needed, &mut sources, "open_graph");
        }

        // 4. DOM heuristic
        if !needed.is_empty() {
            let partial = heuristic::extract(&doc, url, &needed, now_unix);
            collected.merge(partial, &mut needed, &mut sources, "heuristic");
        }

        let site_name = collected.site_name.unwrap_or_default();

        let source_info = match url {
            Some(page_url) => resolve_source(&doc, page_url, &site_name, Some(&json_ld)),
            None => SourceInfo {
                source: String::new(),
                is_aggregator: false,
                resolved: true,
            },
        };

        let description = collected.description.unwrap_or_default();
        let text = common::dedupe_paragraphs(&collected.text.unwrap_or_default());

        ExtractedArticle {
            title: collected.title.unwrap_or_default(),
            authors: collected.authors.unwrap_or_default(),
            publish_date: collected.publish_date,
            category: collected.category.unwrap_or_default(),
            text,
            top_image: collected.top_image,
            images: collected.images.unwrap_or_default(),
            videos: collected.videos.unwrap_or_default(),
            source: source_info.source,
            canonical: collected.canonical.unwrap_or_else(|| url.unwrap_or("").to_string()),
            meta_description: description.clone(),
            description,
            site_name,
            keywords: collected.keywords.unwrap_or_default(),
            language: collected.language.unwrap_or_default(),
            source_is_aggregator: source_info.is_aggregator,
            source_resolved: source_info.resolved,
            field_sources: sources,
        }
    }
}

/// Convenience wrapper matching Python's `extract_article(html, url)`.
pub fn extract_article(html: &str, url: Option<&str>) -> ExtractedArticle {
    ArticleExtractor::new().extract(html, url)
}

/// Extract with an explicit clock (used by tests and deterministic pipelines).
pub fn extract_article_at(html: &str, url: Option<&str>, now_unix: i64) -> ExtractedArticle {
    ArticleExtractor::new().extract_at(html, url, now_unix)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_785_000_000; // ~2026-07-27
    const URL: &str = "https://www.example.com/news/2026/06/01/story";

    fn long_body() -> String {
        "The city council approved the annual budget on Tuesday after a long debate that stretched into the evening. \
         Officials said the and for that this with from are was were be been being in on at words dominate this paragraph. \
         Residents will see the changes take effect next month, and public notices will be posted at every library and community center."
            .to_string()
    }

    #[test]
    fn json_ld_wins_and_other_fields_fall_through() {
        let html = format!(
            r#"<html lang="en"><head>
            <title>Fallback Title | Example</title>
            <script type="application/ld+json">{{
              "@type": "NewsArticle",
              "headline": "LD Headline",
              "datePublished": "2026-06-01T10:00:00Z",
              "author": {{"name": "By Jane Doe"}}
            }}</script>
            <meta property="og:title" content="OG Title">
            <meta property="og:description" content="OG Description">
            <meta property="og:site_name" content="Example News">
            <meta property="og:image" content="https://cdn.example.com/hero.jpg">
            <meta name="keywords" content="news, budget">
            </head><body>
            <article><h1>H1 Title</h1><p>{}</p></article>
            </body></html>"#,
            long_body()
        );
        let out = extract_article_at(&html, Some(URL), NOW);
        assert_eq!(out.title, "LD Headline");
        assert_eq!(out.authors, vec!["Jane Doe"]);
        assert_eq!(out.publish_date_iso().unwrap(), "2026-06-01T10:00:00+00:00");
        assert_eq!(out.description, "OG Description");
        assert_eq!(out.site_name, "Example News");
        assert_eq!(out.top_image.as_deref(), Some("https://cdn.example.com/hero.jpg"));
        assert_eq!(out.images, vec!["https://cdn.example.com/hero.jpg"]);
        assert_eq!(out.keywords, vec!["news", "budget"]);
        assert_eq!(out.language, "en");
        assert_eq!(out.source, "Example News");
        assert!(!out.source_is_aggregator);
        assert!(out.source_resolved);
        assert!(out.field_sources.contains(&("title".into(), "json_ld".into())));
        assert!(out.field_sources.contains(&("description".into(), "open_graph".into())));
        assert!(out.field_sources.contains(&("text".into(), "heuristic".into())));
        assert!(out.text.contains("city council approved"));
    }

    #[test]
    fn open_graph_fields_used_when_json_ld_absent() {
        let html = format!(
            r#"<html lang="hi"><head>
            <meta property="og:title" content="OpenGraph Headline">
            <meta property="og:description" content="Summary here">
            <meta property="og:site_name" content="Daily">
            <meta property="article:published_time" content="2026-06-02T08:30:00+05:30">
            <meta name="author" content="By Priya Nair">
            <meta property="article:section" content="Business">
            <meta property="og:image" content="/img/pic.jpg">
            <link rel="canonical" href="/stories/one">
            </head><body><article><p>{}</p></article></body></html>"#,
            long_body()
        );
        let out = extract_article_at(&html, Some(URL), NOW);
        assert_eq!(out.title, "OpenGraph Headline");
        assert_eq!(out.description, "Summary here");
        assert_eq!(out.site_name, "Daily");
        assert_eq!(out.authors, vec!["Priya Nair"]);
        assert_eq!(out.category, "Business");
        assert_eq!(out.source, "Daily");
        assert_eq!(out.canonical, "https://www.example.com/stories/one");
        assert_eq!(out.top_image.as_deref(), Some("https://www.example.com/img/pic.jpg"));
        assert_eq!(out.publish_date_iso().unwrap(), "2026-06-02T08:30:00+05:30");
        assert_eq!(out.language, "hi");
    }

    #[test]
    fn heuristic_only_page() {
        let html = format!(
            r#"<html><head><title>Budget Debate | Example Site</title></head><body>
            <header>Site header</header>
            <article>
              <h1>Budget Debate</h1>
              <p class="byline">By John Smith</p>
              <p>{}</p>
              <img src="/photos/hero.jpg" width="800" height="500">
              <iframe src="https://www.youtube.com/embed/xyz"></iframe>
            </article>
            <footer>Footer</footer></body></html>"#,
            long_body()
        );
        let out = extract_article_at(&html, Some(URL), NOW);
        assert_eq!(out.title, "Budget Debate");
        assert_eq!(out.authors, vec!["John Smith"]);
        assert_eq!(out.category, "News");
        assert_eq!(out.site_name, "Example");
        assert_eq!(out.canonical, URL);
        assert_eq!(
            out.top_image.as_deref(),
            Some("https://www.example.com/photos/hero.jpg")
        );
        assert_eq!(out.videos, vec!["https://www.youtube.com/embed/xyz"]);
        assert_eq!(out.language, "");
        assert!(out.description.chars().count() <= 300);
        assert!(!out.text.contains("Site header"));
        assert!(!out.text.contains("Footer"));
        assert_eq!(out.source, "Example");
        assert!(out.field_sources.contains(&("title".into(), "heuristic".into())));
    }

    #[test]
    fn empty_document_defaults_match_shape() {
        let empty_url = "https://www.example.com/story";
        let out = extract_article_at("", Some(empty_url), NOW);
        assert_eq!(out.title, "");
        assert!(out.authors.is_empty());
        assert!(out.publish_date.is_none());
        assert_eq!(out.canonical, empty_url);
        assert_eq!(out.meta_description, "");
        // The heuristic derives a site name from the host even for an
        // empty document, and the resolver then returns that as the source.
        assert_eq!(out.site_name, "Example");
        assert_eq!(out.source, "Example");
        assert!(out.source_resolved);
        assert!(
            !out.field_sources.iter().any(|(f, _)| f == "source"),
            "source is resolved separately from field_sources"
        );

        // A URL containing /YYYY/MM/DD/ supplies the heuristic publish date
        // even when the document itself is empty.
        let dated = extract_article_at("", Some(URL), NOW);
        assert_eq!(dated.publish_date_iso().unwrap(), "2026-06-01T00:00:00+00:00");

        let json = out.to_json();
        assert_eq!(json.get("title").unwrap().as_str(), Some(""));
        assert!(json.get("publish_date").unwrap().is_null());
        assert!(json.get("top_image").unwrap().is_null());
        assert_eq!(json.get("meta").unwrap().get("canonical").unwrap().as_str(), Some(empty_url));
        assert_eq!(
            json.get("meta").unwrap().get("source_is_aggregator").unwrap().as_bool(),
            Some(false)
        );
    }

    #[test]
    fn aggregator_source_resolution_runs_in_coordinator() {
        let html = format!(
            r#"<html><head>
            <meta property="og:site_name" content="MSN">
            <meta property="og:title" content="Syndicated Story">
            <link rel="canonical" href="https://www.reuters.com/world/story">
            </head><body><article><p>{}</p></article></body></html>"#,
            long_body()
        );
        let out = extract_article_at(&html, Some("https://www.msn.com/en-us/news/story"), NOW);
        assert_eq!(out.site_name, "MSN");
        assert_eq!(out.source, "Reuters");
        assert!(out.source_is_aggregator);
        assert!(out.source_resolved);

        let json = out.to_json();
        assert_eq!(json.get("source").unwrap().as_str(), Some("Reuters"));
        let meta = json.get("meta").unwrap();
        assert_eq!(meta.get("source_is_aggregator").unwrap().as_bool(), Some(true));
        assert_eq!(meta.get("source_resolved").unwrap().as_bool(), Some(true));
    }

    #[test]
    fn xml_declaration_and_bom_are_stripped() {
        let html = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?><html><head><title>BOM</title></head><body></body></html>";
        let out = extract_article_at(html, None, NOW);
        assert_eq!(out.title, "BOM");
    }

    #[test]
    fn json_ld_cache_not_affected_by_second_extract() {
        let html = r#"<script type="application/ld+json">{"@type":"Article","headline":"One"}</script>"#;
        let a = extract_article_at(html, None, NOW);
        let b = extract_article_at(html, None, NOW);
        assert_eq!(a.title, "One");
        assert_eq!(b.title, "One");
        // Fields absent from all strategies still appear in JSON with defaults.
        let v = a.to_json();
        assert_eq!(v.get("authors").unwrap().as_array().unwrap().len(), 0);
        assert_eq!(v.get("category").unwrap().as_str(), Some(""));
        let parsed: Value = serde_json::from_str(&v.to_string()).unwrap();
        assert_eq!(parsed.get("title").unwrap().as_str(), Some("One"));
    }

    #[test]
    fn microdata_fills_fields_json_ld_misses() {
        let html = format!(
            r#"<html><head><title>Ignored Title Tag</title></head><body>
            <article itemscope itemtype="https://schema.org/NewsArticle">
              <h1 itemprop="headline">Microdata Headline</h1>
              <span itemprop="author" itemscope itemtype="https://schema.org/Person">
                <span itemprop="name">By Jane Doe</span>
              </span>
              <time itemprop="datePublished" datetime="2026-06-01T10:00:00Z">June 1</time>
              <img itemprop="image" src="/img/hero.jpg">
              <p itemprop="description">A microdata description.</p>
              <p>{}</p>
            </article>
            </body></html>"#,
            long_body()
        );
        let out = extract_article_at(&html, Some(URL), NOW);
        assert_eq!(out.title, "Microdata Headline");
        assert_eq!(out.authors, vec!["Jane Doe"]);
        assert_eq!(out.publish_date_iso().unwrap(), "2026-06-01T10:00:00+00:00");
        assert_eq!(out.description, "A microdata description.");
        assert_eq!(
            out.top_image.as_deref(),
            Some("https://www.example.com/img/hero.jpg")
        );
        assert!(out.field_sources.contains(&("title".into(), "microdata".into())));
        assert!(out.field_sources.contains(&("authors".into(), "microdata".into())));
        assert!(out.field_sources.contains(&("text".into(), "heuristic".into())));
    }

    #[test]
    fn duplicate_paragraphs_removed_from_text() {
        let unique = "Markets rallied on Tuesday as investors welcomed the central bank decision \
            to hold interest rates steady for a third straight quarter amid cooling inflation data."
            .to_string();
        let html = format!(
            r#"<html><head><title>Dedupe Test</title></head><body>
            <article><h1>Dedupe Test</h1>
            <p>{0}</p>
            <p>{0}</p>
            <p>{1}</p>
            </article></body></html>"#,
            long_body(),
            unique
        );
        let out = extract_article_at(&html, Some(URL), NOW);
        assert_eq!(out.text.matches("city council approved").count(), 1);
        assert!(out.text.contains("Markets rallied"));
    }
}

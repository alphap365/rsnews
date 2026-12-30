//! OpenGraph / Twitter Card / article meta-tag strategy, mirroring
//! `OpenGraphStrategy` in `core/strategies.py`.

use crate::rsnews::html::Document;

use super::common::{
    absolutize, clean_author_name, dedupe_strings, is_junk_image, link_href, meta_first,
    root_lang, take_first_chars, valid_date, Needed, Partial,
};

const AUTHOR_META: &[&str] = &[
    "author",
    "article:author",
    "byline",
    "dc.creator",
    "sailthru.author",
];
const DATE_META: &[&str] = &[
    "article:published_time",
    "datePublished",
    "pubdate",
    "publish_date",
    "og:published_time",
    "datetime",
    "date",
];

fn breadcrumb_category(doc: &Document) -> Option<String> {
    let mut seen: Vec<usize> = Vec::new();
    for id in doc.iter() {
        let node = doc.node(id);
        if !node.is_element() {
            continue;
        }
        let has_breadcrumb_class = doc
            .attr(id, "class")
            .is_some_and(|c| c.contains("breadcrumb"));
        let is_nav = doc.is_tag(id, "nav")
            && matches!(doc.attr(id, "aria-label"), Some("breadcrumb") | Some("Breadcrumb"));
        if !has_breadcrumb_class && !is_nav {
            continue;
        }
        for anchor in doc.descendants_by_tag(id, "a") {
            if seen.contains(&anchor) {
                continue;
            }
            seen.push(anchor);
            // XPath `//a/text()` selects direct text children of <a>.
            let raw = super::common::own_text(doc, anchor);
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if lower == "home" || lower == "homepage" {
                continue;
            }
            return Some(trimmed.to_string());
        }
    }
    None
}

pub(crate) fn extract(
    doc: &Document,
    url: Option<&str>,
    needed: &Needed,
    now_unix: i64,
) -> Partial {
    let mut out = Partial::default();

    if needed.contains("title") {
        let v = meta_first(doc, "og:title", "property")
            .filter(|s| !s.is_empty())
            .or_else(|| meta_first(doc, "twitter:title", "name").filter(|s| !s.is_empty()));
        if let Some(v) = v {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                out.title = Some(trimmed.to_string());
            }
        }
    }

    if needed.contains("description") {
        let v = meta_first(doc, "og:description", "property")
            .filter(|s| !s.is_empty())
            .or_else(|| meta_first(doc, "description", "name").filter(|s| !s.is_empty()))
            .or_else(|| meta_first(doc, "twitter:description", "name").filter(|s| !s.is_empty()));
        if let Some(v) = v {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                out.description = Some(trimmed.to_string());
            }
        }
    }

    if needed.contains("site_name") {
        if let Some(v) = meta_first(doc, "og:site_name", "property").filter(|s| !s.is_empty()) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                out.site_name = Some(trimmed.to_string());
            }
        }
    }

    if needed.contains("canonical") {
        if let Some(c) = link_href(doc, "canonical") {
            let abs = absolutize(&c, url);
            if !abs.is_empty() {
                out.canonical = Some(abs);
            }
        }
    }

    if needed.contains("authors") {
        let mut names: Vec<String> = Vec::new();
        for name in AUTHOR_META {
            for meta in doc.by_tag("meta") {
                let matches = doc.attr(meta, "name") == Some(*name)
                    || doc.attr(meta, "property") == Some(*name);
                if !matches {
                    continue;
                }
                let Some(v) = doc.attr(meta, "content") else { continue };
                if v.trim().is_empty() {
                    continue;
                }
                if let Some(cleaned) = clean_author_name(v) {
                    names.push(cleaned);
                }
            }
        }
        let deduped = dedupe_strings(names);
        if !deduped.is_empty() {
            out.authors = Some(deduped);
        }
    }

    if needed.contains("publish_date") {
        'outer: for name in DATE_META {
            for meta in doc.by_tag("meta") {
                let matches = doc.attr(meta, "name") == Some(*name)
                    || doc.attr(meta, "property") == Some(*name);
                if !matches {
                    continue;
                }
                let Some(v) = doc.attr(meta, "content") else { continue };
                if let Some(parsed) = valid_date(v, now_unix) {
                    out.publish_date = Some(parsed);
                    break 'outer;
                }
            }
        }
    }

    if needed.contains("category") {
        let v = breadcrumb_category(doc)
            .or_else(|| meta_first(doc, "article:section", "property").filter(|s| !s.is_empty()))
            .or_else(|| meta_first(doc, "og:section", "property").filter(|s| !s.is_empty()));
        if let Some(v) = v {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                out.category = Some(trimmed.to_string());
            }
        }
    }

    if needed.contains("keywords") {
        if let Some(kw) = meta_first(doc, "keywords", "name").filter(|s| !s.is_empty()) {
            if !kw.trim().is_empty() {
                let items: Vec<String> = kw
                    .split(',')
                    .map(|k| k.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .collect();
                if !items.is_empty() {
                    out.keywords = Some(items);
                }
            }
        }
    }

    if needed.contains("language") {
        let lang = root_lang(doc)
            .filter(|s| !s.is_empty())
            .or_else(|| meta_first(doc, "og:locale", "property").filter(|s| !s.is_empty()));
        if let Some(lang) = lang {
            let short = take_first_chars(&lang, 2);
            if !short.is_empty() {
                out.language = Some(short);
            }
        }
    }

    if needed.contains("top_image") || needed.contains("images") {
        let v = meta_first(doc, "og:image", "property")
            .filter(|s| !s.is_empty())
            .or_else(|| meta_first(doc, "twitter:image", "name").filter(|s| !s.is_empty()));
        if let Some(v) = v {
            if !is_junk_image(&v) {
                let abs_url = absolutize(&v, url);
                if !abs_url.is_empty() {
                    if needed.contains("top_image") {
                        out.top_image = Some(abs_url.clone());
                    }
                    if needed.contains("images") {
                        out.images = Some(vec![abs_url]);
                    }
                }
            }
        }
    }

    if needed.contains("videos") {
        let v = meta_first(doc, "og:video", "property")
            .filter(|s| !s.is_empty())
            .or_else(|| meta_first(doc, "og:video:url", "property").filter(|s| !s.is_empty()));
        if let Some(v) = v {
            out.videos = Some(vec![v]);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::extract::common::all_needed;

    const NOW: i64 = 1_785_000_000;
    const URL: &str = "https://example.com/news/story";

    #[test]
    fn extracts_meta_fields() {
        let html = r#"<html lang="en-US"><head>
            <meta property="og:title" content=" OG Title ">
            <meta property="og:description" content="Desc">
            <meta property="og:site_name" content="Example">
            <link rel="canonical" href="https://example.com/canonical">
            <meta name="author" content="By Jane Doe">
            <meta property="article:published_time" content="2026-06-01T10:00:00Z">
            <meta property="article:section" content="World">
            <meta name="keywords" content="alpha, beta , , gamma">
            <meta property="og:image" content="/images/hero.jpg">
            <meta property="og:video" content="https://video.example/embed/1">
        </head></html>"#;
        let doc = Document::parse_html(html);
        let out = extract(&doc, Some(URL), &all_needed(), NOW);
        assert_eq!(out.title.as_deref(), Some("OG Title"));
        assert_eq!(out.description.as_deref(), Some("Desc"));
        assert_eq!(out.site_name.as_deref(), Some("Example"));
        assert_eq!(out.canonical.as_deref(), Some("https://example.com/canonical"));
        assert_eq!(out.authors.as_deref(), Some(&["Jane Doe".to_string()][..]));
        assert_eq!(out.publish_date.unwrap().to_iso_utc(), "2026-06-01T10:00:00Z");
        assert_eq!(out.category.as_deref(), Some("World"));
        assert_eq!(
            out.keywords.as_deref(),
            Some(&["alpha".to_string(), "beta".to_string(), "gamma".to_string()][..])
        );
        assert_eq!(out.language.as_deref(), Some("en"));
        assert_eq!(out.images.as_deref(), Some(&["https://example.com/images/hero.jpg".to_string()][..]));
        assert_eq!(out.top_image.as_deref(), Some("https://example.com/images/hero.jpg"));
        assert_eq!(out.videos.as_deref(), Some(&["https://video.example/embed/1".to_string()][..]));
    }

    #[test]
    fn twitter_and_name_fallbacks() {
        let html = r#"<meta name="twitter:title" content="Twitter Title">
            <meta name="description" content="Name Desc">
            <meta name="twitter:description" content="TW Desc">
            <meta name="twitter:image" content="https://cdn.example/tw.jpg">
            <meta property="og:locale" content="hi_IN">"#;
        let doc = Document::parse_html(html);
        let out = extract(&doc, Some(URL), &all_needed(), NOW);
        assert_eq!(out.title.as_deref(), Some("Twitter Title"));
        assert_eq!(out.description.as_deref(), Some("Name Desc"));
        assert_eq!(out.language.as_deref(), Some("hi"));
        assert_eq!(out.top_image.as_deref(), Some("https://cdn.example/tw.jpg"));
        assert_eq!(out.site_name, None);
    }

    #[test]
    fn breadcrumb_beats_section_meta() {
        let html = r#"<nav aria-label="breadcrumb"><a href="/">Home</a>
            <a href="/business">Business</a><a href="/business/markets">Markets</a></nav>
            <meta property="article:section" content="Ignored">"#;
        let doc = Document::parse_html(html);
        let out = extract(&doc, None, &all_needed(), NOW);
        assert_eq!(out.category.as_deref(), Some("Business"));

        let html2 = r#"<div class="breadcrumb"><a>Home</a><a>  Science </a></div>"#;
        let doc2 = Document::parse_html(html2);
        let out2 = extract(&doc2, None, &all_needed(), NOW);
        assert_eq!(out2.category.as_deref(), Some("Science"));
    }

    #[test]
    fn junk_images_are_rejected() {
        let html = r#"<meta property="og:image" content="https://example.com/favicon.ico">"#;
        let doc = Document::parse_html(html);
        let out = extract(&doc, Some(URL), &all_needed(), NOW);
        assert!(out.images.is_none());
        assert!(out.top_image.is_none());
    }

    #[test]
    fn date_meta_falls_through_invalid_values() {
        let html = r#"<html><head>
            <meta property="article:published_time" content="1800-01-01">
            <meta name="date" content="2026-06-05T12:00:00Z">
            </head></html>"#;
        let doc = Document::parse_html(html);
        let out = extract(&doc, None, &all_needed(), NOW);
        assert_eq!(out.publish_date.unwrap().to_iso_utc(), "2026-06-05T12:00:00Z");
    }

    #[test]
    fn multiple_author_metas_dedupe() {
        let html = r#"<meta name="author" content="Jane Doe">
            <meta property="article:author" content="Jane Doe">
            <meta name="author" content="John Smith">"#;
        let doc = Document::parse_html(html);
        let out = extract(&doc, Some(URL), &all_needed(), NOW);
        assert_eq!(
            out.authors.as_deref(),
            Some(&["Jane Doe".to_string(), "John Smith".to_string()][..])
        );
    }
}

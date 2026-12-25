//! JSON-LD (schema.org) extraction strategy.
//!
//! Parses every `<script type="application/ld+json">` block, flattens
//! `@graph` containers, and lets article-typed items override fields from
//! non-article items. Mirrors `JsonLdStrategy` in `core/strategies.py`.

use crate::rsnews::html::Document;
use serde_json::Value;
use crate::rsnews::util::dates;

use super::common::{
    absolutize, clean_author_name, dedupe_strings, take_first_chars, valid_date, Needed, Partial,
};

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
    }
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        _ => serde_json::to_string(value).unwrap_or_default(),
    }
}

/// Expanded JSON-LD items (one per top-level/@graph entry) across all blocks.
pub(crate) fn parse_json_ld_items(doc: &Document) -> Vec<Value> {
    let mut all: Vec<Value> = Vec::new();
    for script in doc.by_tag("script") {
        if doc.attr(script, "type") != Some("application/ld+json") {
            continue;
        }
        let raw = doc.raw_text(script);
        let Ok(parsed) = serde_json::from_str::<Value>(raw.trim()) else { continue };

        let mut expanded: Vec<Value> = Vec::new();
        let mut push_item = |item: Value| {
            if let Value::Object(_) = &item {
                if let Some(graph) = item.get("@graph") {
                    if let Value::Array(items) = graph {
                        for g in items {
                            expanded.push(g.clone());
                        }
                        return;
                    }
                }
            }
            expanded.push(item);
        };
        match parsed {
            Value::Array(items) => {
                for item in items {
                    push_item(item);
                }
            }
            other => push_item(other),
        }
        all.extend(expanded);
    }
    all
}

/// Parse and merge all JSON-LD blocks in the document.
pub(crate) fn parse_json_ld(doc: &Document) -> Value {
    let mut data = Value::Object(serde_json::Map::new());
    for item in parse_json_ld_items(doc) {
        let Value::Object(entries) = &item else { continue };
        let schema_type = match item.get("@type") {
            Some(v) => value_to_string(v),
            None => String::new(),
        };
        let is_article = schema_type.contains("Article") || schema_type.contains("BlogPosting");
        for (key, value) in entries {
            let key_present = data.get(key).is_some();
            if !key_present || is_article {
                if let Value::Object(map) = &mut data {
                    map.insert(key.clone(), value.clone());
                }
            }
        }
    }
    data
}

fn candidate_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => {
            let secs = n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0);
            Some(dates::DateTime::from_unix(secs).to_iso_utc())
        }
        _ => None,
    }
}

pub(crate) fn extract(
    doc: &Document,
    ld: &Value,
    url: Option<&str>,
    needed: &Needed,
    now_unix: i64,
) -> Partial {
    let mut out = Partial::default();
    if ld.as_object().is_none_or(|o| o.is_empty()) {
        return out;
    }

    if needed.contains("title") {
        let val = match ld.get("headline") {
            Some(v) if truthy(Some(v)) => Some(v),
            _ => ld.get("name").filter(|v| truthy(Some(v))),
        };
        if let Some(Value::String(s)) = val {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                out.title = Some(trimmed.to_string());
            }
        }
    }

    if needed.contains("authors") {
        let authors = extract_authors(ld);
        if !authors.is_empty() {
            out.authors = Some(authors);
        }
    }

    if needed.contains("publish_date") {
        // Earliest plausible datePublished among article-typed blocks wins:
        // some publishers emit a second schema block whose datePublished is
        // really the modified time (CIO shape), which would otherwise
        // override the true publish date during merging.
        let mut best: Option<crate::rsnews::util::dates::DateTime> = None;
        for item in parse_json_ld_items(doc) {
            let schema_type = item.get("@type").map(value_to_string).unwrap_or_default();
            if !(schema_type.contains("Article") || schema_type.contains("BlogPosting")) {
                continue;
            }
            for key in ["datePublished", "dateCreated"] {
                let Some(v) = item.get(key).filter(|v| truthy(Some(v))) else { continue };
                let Some(candidate) = candidate_string(v) else { continue };
                if let Some(parsed) = valid_date(&candidate, now_unix) {
                    if best.as_ref().is_none_or(|current| parsed.unix() < current.unix()) {
                        best = Some(parsed);
                    }
                }
            }
        }
        if let Some(parsed) = best {
            out.publish_date = Some(parsed);
        } else {
            for key in ["datePublished", "dateCreated", "dateModified"] {
                let Some(v) = ld.get(key).filter(|v| truthy(Some(v))) else {
                    continue;
                };
                let Some(candidate) = candidate_string(v) else { continue };
                if let Some(parsed) = valid_date(&candidate, now_unix) {
                    out.publish_date = Some(parsed);
                    break;
                }
            }
        }
    }

    if needed.contains("category") {
        if let Some(sect) = ld.get("articleSection").filter(|v| truthy(Some(v))) {
            let category = match sect {
                Value::String(s) => s.clone(),
                Value::Array(items) => items.first().map(value_to_string).unwrap_or_default(),
                other => value_to_string(other),
            };
            if !category.is_empty() {
                out.category = Some(category);
            }
        }
    }

    if needed.contains("description") {
        if let Some(Value::String(desc)) = ld.get("description") {
            let trimmed = desc.trim();
            if !trimmed.is_empty() {
                out.description = Some(trimmed.to_string());
            }
        }
    }

    if needed.contains("site_name") {
        if let Some(Value::Object(_)) = ld.get("publisher") {
            if let Some(publisher) = ld.get("publisher") {
                if let Some(name) = publisher.get("name").filter(|v| truthy(Some(v))) {
                    let name = value_to_string(name);
                    if !name.is_empty() {
                        out.site_name = Some(name);
                    }
                }
            }
        }
    }

    if needed.contains("top_image") || needed.contains("images") {
        let imgs = extract_images(ld, url);
        if !imgs.is_empty() {
            if needed.contains("top_image") {
                out.top_image = Some(imgs[0].clone());
            }
            if needed.contains("images") {
                out.images = Some(imgs);
            }
        }
    }

    if needed.contains("videos") {
        let vids = extract_videos(ld);
        if !vids.is_empty() {
            out.videos = Some(vids);
        }
    }

    if needed.contains("language") {
        if let Some(Value::String(lang)) = ld.get("inLanguage") {
            let short = take_first_chars(lang, 2);
            if !short.is_empty() {
                out.language = Some(short);
            }
        }
    }

    out
}

fn extract_authors(ld: &Value) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Some(auth) = ld.get("author") {
        match auth {
            Value::String(s) => names.push(s.clone()),
            Value::Object(_) => {
                if let Some(name) = auth.get("name").and_then(Value::as_str) {
                    if truthy(auth.get("name")) {
                        names.push(name.to_string());
                    }
                }
            }
            Value::Array(items) => {
                for a in items {
                    match a {
                        Value::Object(_) => {
                            if let Some(name) = a.get("name").and_then(Value::as_str) {
                                if truthy(a.get("name")) {
                                    names.push(name.to_string());
                                }
                            }
                        }
                        Value::String(s) => names.push(s.clone()),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let cleaned = names
        .iter()
        .filter(|n| !n.is_empty())
        .filter_map(|n| clean_author_name(n));
    dedupe_strings(cleaned.collect())
}

fn extract_images(ld: &Value, url: Option<&str>) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    if let Some(img) = ld.get("image") {
        match img {
            Value::String(s) => urls.push(s.clone()),
            Value::Object(_) => {
                if let Some(u) = img.get("url").filter(|v| truthy(Some(v))) {
                    if let Some(s) = u.as_str() {
                        urls.push(s.to_string());
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    match item {
                        Value::String(s) => urls.push(s.clone()),
                        Value::Object(_) => {
                            if let Some(u) = item.get("url").filter(|v| truthy(Some(v))) {
                                if let Some(s) = u.as_str() {
                                    urls.push(s.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let absolute = urls
        .into_iter()
        .filter(|u| !u.is_empty())
        .map(|u| absolutize(&u, url))
        .filter(|u| !u.is_empty());
    dedupe_strings(absolute.collect())
}

fn extract_videos(ld: &Value) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let candidates: Vec<&Value> = match ld.get("video") {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(v) if truthy(Some(v)) => vec![v],
        _ => Vec::new(),
    };
    for v in candidates {
        if let Value::Object(_) = v {
            let pick = match v.get("contentUrl") {
                Some(u) if truthy(Some(u)) => Some(u),
                _ => v.get("embedUrl").filter(|u| truthy(Some(u))),
            };
            if let Some(Value::String(s)) = pick {
                urls.push(s.clone());
            }
        }
    }
    dedupe_strings(urls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::extract::common::{all_needed, Needed};
    use crate::rsnews::html::Document;

    fn needed(fields: &[&'static str]) -> Needed {
        fields.iter().copied().collect()
    }

    const NOW: i64 = 1_785_000_000; // ~2026-07

    #[test]
    fn parses_simple_article() {
        let html = r#"<html><head><script type="application/ld+json">
        {
          "@context": "https://schema.org",
          "@type": "NewsArticle",
          "headline": " Big Story ",
          "datePublished": "2026-06-01T10:00:00Z",
          "dateModified": "2026-06-02T10:00:00Z",
          "author": [{"@type":"Person","name":"Jane Doe"}, "John Smith"],
          "articleSection": "Politics",
          "description": "  A description. ",
          "publisher": {"@type":"Organization","name":"Example News"},
          "image": [{"url":"/img/one.jpg"}, "https://cdn.example/two.jpg"],
          "video": {"contentUrl": "https://video.example/v.mp4"},
          "inLanguage": "en-US"
        }
        </script></head><body></body></html>"#;
        let doc = Document::parse_html(html);
        let ld = parse_json_ld(&doc);
        let out = extract(&doc, &ld, Some("https://example.com/news/story"), &all_needed(), NOW);
        assert_eq!(out.title.as_deref(), Some("Big Story"));
        assert_eq!(out.authors.as_deref(), Some(&["Jane Doe".to_string(), "John Smith".to_string()][..]));
        assert_eq!(out.publish_date.unwrap().to_iso_utc(), "2026-06-01T10:00:00Z");
        assert_eq!(out.category.as_deref(), Some("Politics"));
        assert_eq!(out.description.as_deref(), Some("A description."));
        assert_eq!(out.site_name.as_deref(), Some("Example News"));
        assert_eq!(
            out.images.as_deref(),
            Some(
                &[
                    "https://example.com/img/one.jpg".to_string(),
                    "https://cdn.example/two.jpg".to_string()
                ][..]
            )
        );
        assert_eq!(out.top_image.as_deref(), Some("https://example.com/img/one.jpg"));
        assert_eq!(out.videos.as_deref(), Some(&["https://video.example/v.mp4".to_string()][..]));
        assert_eq!(out.language.as_deref(), Some("en"));
    }

    #[test]
    fn graph_and_article_override_placeholder_fields() {
        let html = r#"<html><head><script type="application/ld+json">
        {"@graph": [
          {"@type": "Organization", "name": "Site Org"},
          {"@type": "NewsArticle", "headline": "Graph Headline", "author": "By Priya Nair"}
        ]}
        </script><script type="application/ld+json">not json</script></head></html>"#;
        let doc = Document::parse_html(html);
        let ld = parse_json_ld(&doc);
        let out = extract(&doc, &ld, None, &needed(&["title", "authors"]), NOW);
        assert_eq!(out.title.as_deref(), Some("Graph Headline"));
        assert_eq!(out.authors.as_deref(), Some(&["Priya Nair".to_string()][..]));
    }

    #[test]
    fn rejects_implausible_dates_and_falls_through_keys() {
        let html = r#"<script type="application/ld+json">
        {"@type":"Article","datePublished":"1800-01-01","dateCreated":"2026-06-03T00:00:00Z"}
        </script>"#;
        let doc = Document::parse_html(html);
        let ld = parse_json_ld(&doc);
        let out = extract(&doc, &ld, None, &needed(&["publish_date"]), NOW);
        assert_eq!(out.publish_date.unwrap().to_iso_utc(), "2026-06-03T00:00:00Z");
    }

    #[test]
    fn respects_needed_fields() {
        let html = r#"<script type="application/ld+json">
        {"@type":"Article","headline":"H","description":"D"}</script>"#;
        let doc = Document::parse_html(html);
        let ld = parse_json_ld(&doc);
        let out = extract(&doc, &ld, None, &needed(&["description"]), NOW);
        assert!(out.title.is_none());
        assert_eq!(out.description.as_deref(), Some("D"));
    }

    #[test]
    fn empty_or_invalid_blocks_are_ignored() {
        let doc = Document::parse_html("<script type='application/ld+json'>{}</script>");
        let ld = parse_json_ld(&doc);
        assert_eq!(ld.as_object().unwrap().len(), 0);
        let out = extract(&doc, &ld, None, &all_needed(), NOW);
        assert!(out.title.is_none());
    }

    #[test]
    fn earliest_article_date_published_wins_over_modified_block() {
        // CIO shape: a correct Article block + a later NewsArticle block
        // whose datePublished is really its modified time.
        let html = r#"<script type="application/ld+json">
        {"@graph":[{"@type":"Article","headline":"H","datePublished":"2026-06-18T13:43:31+00:00","dateModified":"2026-06-25T02:01:51-08:00"}]}
        </script><script type="application/ld+json">
        {"@type":"NewsArticle","headline":"H","datePublished":"2026-06-25T10:01:51Z","dateModified":"2026-06-25T10:01:51Z"}
        </script>"#;
        let doc = Document::parse_html(html);
        let ld = parse_json_ld(&doc);
        let out = extract(&doc, &ld, None, &needed(&["publish_date"]), NOW);
        assert_eq!(out.publish_date.unwrap().to_iso_utc(), "2026-06-18T13:43:31Z");
    }

    #[test]
    fn truthy_handles_empty_values() {
        assert!(!truthy(Some(&Value::String(String::new()))));
        assert!(!truthy(Some(&Value::Array(vec![]))));
        assert!(!truthy(Some(&Value::Number(0.into()))));
        assert!(truthy(Some(&Value::String("x".into()))));
    }
}

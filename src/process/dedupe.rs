//! Exact-URL duplicate merging — mirrors `processing/dedupe.py`.
//!
//! Records for the same normalized URL are merged (best record wins
//! field-wise, source names unioned into `sources`); distinct-but-similar
//! stories are kept — clustering handles those later.

use serde_json::Value;

use crate::rsnews::model::Article;
use crate::rsnews::util::url;

fn is_aggregator(article: &Article) -> bool {
    article.aggregator
        || url::is_aggregator_source(&article.source)
        || article.source.to_ascii_lowercase().contains("google news")
}

/// Count of populated fields, one of the merge-priority signals.
fn populated_fields(article: &Article) -> usize {
    article
        .to_json()
        .as_object()
        .map(|obj| obj.values().filter(|v| !value_is_empty(v)).count())
        .unwrap_or(0)
}

fn value_is_empty(value: &Value) -> bool {
    matches!(value, Value::Null)
        || value.as_str().is_some_and(|s| s.is_empty())
        || value.as_array().is_some_and(|a| a.is_empty())
        || value.as_object().is_some_and(|o| o.is_empty())
}

fn priority(article: &Article) -> (bool, usize, usize) {
    let text_len = article.body().chars().count();
    (!is_aggregator(article), text_len, populated_fields(article))
}

fn merge_same_url(existing: &Article, incoming: &Article) -> Article {
    let (primary, secondary) = if priority(incoming) > priority(existing) {
        (incoming, existing)
    } else {
        (existing, incoming)
    };
    // Merge on JSON maps: start from secondary, overlay primary's
    // non-empty fields (Python dict-merge semantics), then from_json.
    let mut merged = secondary.to_json();
    if let (Some(merged_obj), Some(primary_obj)) =
        (merged.as_object_mut(), primary.to_json().as_object().cloned())
    {
        for (key, value) in primary_obj {
            if !value_is_empty(&value) {
                merged_obj.insert(key, value);
            }
        }
    }
    let mut sources: Vec<String> = Vec::new();
    for name in existing.source_names().into_iter().chain(incoming.source_names()) {
        if !sources.contains(&name) {
            sources.push(name);
        }
    }
    let mut article = Article::from_json(&merged);
    if !sources.is_empty() {
        article.sources = sources;
    }
    article
}

/// Merge records for the same normalized URL. Articles without URLs are
/// kept (they cannot be safely identified as duplicates).
pub fn dedupe_articles(articles: Vec<Article>) -> Vec<Article> {
    let mut index_by_key: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut merged: Vec<Article> = Vec::new();
    for art in articles {
        if art.url.is_empty() {
            merged.push(art);
            continue;
        }
        let key = url::normalize(&art.url);
        match index_by_key.get(&key) {
            Some(&index) => {
                merged[index] = merge_same_url(&merged[index].clone(), &art);
            }
            None => {
                index_by_key.insert(key, merged.len());
                merged.push(art);
            }
        }
    }
    merged
}

/// Dedupe key for a URL (scheme/www/default-port/tracking-param insensitive).
pub fn normalize_url(url: &str) -> String {
    url::normalize(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(title: &str, url: &str, source: &str) -> Article {
        Article::new(title, url, source)
    }

    #[test]
    fn merges_same_normalized_url_and_unions_sources() {
        let mut a = art("Story", "https://www.example.com/news/story/", "Example");
        a.description = "short".into();
        let mut b = art("Story", "http://example.com/news/story?utm_source=x", "Other Outlet");
        b.text = "a much longer body of text here".into();
        b.description = "richer description".into();
        let out = dedupe_articles(vec![a, b]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "a much longer body of text here");
        assert!(out[0].sources.contains(&"Example".to_string()));
        assert!(out[0].sources.contains(&"Other Outlet".to_string()));
    }

    #[test]
    fn keeps_distinct_and_urlless_articles() {
        let out = dedupe_articles(vec![
            art("A", "https://a.com/1", "A"),
            art("B", "https://a.com/2", "B"),
            art("C", "", "C"),
            art("D", "", "D"),
        ]);
        assert_eq!(out.len(), 4);
    }

    #[test]
    fn normalize_url_matches_python_semantics() {
        assert_eq!(
            normalize_url("https://www.Example.com:443/Story/?utm_source=x&b=2&a=1#top"),
            "example.com/Story?a=1&b=2"
        );
    }
}

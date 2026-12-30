//! Exact-URL duplicate merging — mirrors `processing/dedupe.py`.
//!
//! Records for the same normalized URL are merged (best record wins
//! field-wise, source names unioned into `sources`); distinct-but-similar
//! stories are kept — clustering handles those later.

use serde_json::Value;

use crate::model::Article;
use crate::util::url;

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

/// Options for near-duplicate merging using 64-bit SimHash over shingles.
#[derive(Clone, Debug, PartialEq)]
pub struct NearDedupeOptions {
    /// Maximum SimHash Hamming distance to treat two records as duplicates.
    pub max_hamming: u32,
    /// Include article body text in the fingerprint (title is always used).
    pub use_body: bool,
}

impl Default for NearDedupeOptions {
    fn default() -> Self {
        NearDedupeOptions { max_hamming: 6, use_body: true }
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 64-bit SimHash over lowercased token unigrams and bigrams.
pub fn simhash64(text: &str) -> u64 {
    let tokens = crate::util::text::tokenize(text);
    if tokens.is_empty() {
        return 0;
    }
    let mut weights = [0i32; 64];
    let mut feed = |feature: &str| {
        let hash = fnv1a64(feature.as_bytes());
        for (bit, weight) in weights.iter_mut().enumerate() {
            if (hash >> bit) & 1 == 1 {
                *weight += 1;
            } else {
                *weight -= 1;
            }
        }
    };
    for token in &tokens {
        feed(token);
    }
    for pair in tokens.windows(2) {
        feed(&format!("{} {}", pair[0], pair[1]));
    }
    let mut out = 0u64;
    for (bit, weight) in weights.iter().enumerate() {
        if *weight > 0 {
            out |= 1u64 << bit;
        }
    }
    out
}

/// Hamming distance between two SimHash fingerprints.
pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

fn near_fingerprint(article: &Article, use_body: bool) -> u64 {
    let mut text = article.title.clone();
    if use_body {
        text.push(' ');
        text.push_str(article.body());
    }
    simhash64(&text)
}

/// Exact-URL dedupe followed by near-duplicate merging: records whose title
/// + body SimHash falls within `options.max_hamming` are merged (sources
/// unioned, richer record wins field-wise). Candidate pairs are found via
/// 4-band LSH buckets (16 bits per band) rather than comparing every pair.
pub fn dedupe_articles_near(
    articles: Vec<Article>,
    options: &NearDedupeOptions,
) -> Vec<Article> {
    let deduped = dedupe_articles(articles);
    let mut merged: Vec<Article> = Vec::new();
    let mut fingerprints: Vec<u64> = Vec::new();
    let mut buckets: std::collections::HashMap<u32, Vec<usize>> =
        std::collections::HashMap::new();
    for article in deduped {
        let fingerprint = near_fingerprint(&article, options.use_body);
        let mut candidates = std::collections::HashSet::new();
        for band in 0..4u32 {
            let value = ((fingerprint >> (band * 16)) & 0xffff) as u32;
            let key = (band << 16) | value;
            if let Some(indices) = buckets.get(&key) {
                candidates.extend(indices.iter().copied());
            }
        }
        let duplicate = candidates.into_iter().find(|&index| {
            hamming_distance(fingerprints[index], fingerprint) <= options.max_hamming
        });
        if let Some(index) = duplicate {
            merged[index] = merge_same_url(&merged[index].clone(), &article);
            continue;
        }
        let index = merged.len();
        for band in 0..4u32 {
            let value = ((fingerprint >> (band * 16)) & 0xffff) as u32;
            let key = (band << 16) | value;
            buckets.entry(key).or_default().push(index);
        }
        fingerprints.push(fingerprint);
        merged.push(article);
    }
    merged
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

    #[test]
    fn near_dedupe_merges_syndicated_copy_and_keeps_distinct() {
        let body = "The city council approved the annual budget on Tuesday after a long debate. \
            Officials said the budget will fund schools, roads, and hospitals across the district. \
            The mayor praised the budget as a milestone for residents everywhere.";
        let mut a = art("Council approves annual budget", "https://a.com/1", "A News");
        a.description = body.into();
        a.text = body.into();
        let mut b = art("Council approves annual budget today", "https://b.com/2", "B Wire");
        b.description = body.into();
        b.text = format!("{body} Residents welcomed the announcement.");
        let mut c = art("Monsoon arrives early over Kerala", "https://c.com/3", "Weather");
        c.description = "The southwest monsoon reached the Kerala coast a week early.".into();
        c.text = c.description.clone();
        let out = dedupe_articles_near(vec![a, b, c], &NearDedupeOptions::default());
        assert_eq!(out.len(), 2);
        assert!(out[0].sources.contains(&"A News".to_string()));
        assert!(out[0].sources.contains(&"B Wire".to_string()));
    }

    #[test]
    fn simhash_hamming_distance_bounds() {
        let a = simhash64("climate policy summit emissions targets");
        let b = simhash64("climate policy summit emissions targets");
        assert_eq!(hamming_distance(a, b), 0);
        let c = simhash64("local sports team wins championship final");
        assert!(hamming_distance(a, c) > 0);
        assert!(hamming_distance(a, c) <= 64);
    }
}

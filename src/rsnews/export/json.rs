//! JSON export — schema-versioned envelope, internal keys stripped by
//! default. Mirrors `export/json.py`.

use std::path::Path;

use serde_json::Value;

use crate::rsnews::error::Result;
use crate::rsnews::model::Article;
use crate::rsnews::process::Cluster;
use crate::rsnews::util::dates;

use super::{article_value, cluster_value, serialize, write_output};

pub const SCHEMA_VERSION: &str = "1.0";

const INTERNAL_KEYS: &[&str] = &[
    "_tier",
    "_aggregator_source",
    "_field_sources",
    "_full_content",
    "_full_content_reason",
    "_cluster_size",
];

#[derive(Clone, Debug)]
pub struct JsonOptions {
    /// `Some(2)` default; `None` = compact. `Some(n)` = n-space indent.
    pub indent: Option<usize>,
    pub envelope: bool,
    pub include_internal: bool,
    pub generated_at: Option<String>,
    pub extra_meta: Vec<(String, Value)>,
}

impl Default for JsonOptions {
    fn default() -> Self {
        JsonOptions {
            indent: Some(2),
            envelope: true,
            include_internal: false,
            generated_at: None,
            extra_meta: Vec::new(),
        }
    }
}

fn sanitize(mut value: Value, include_internal: bool) -> Value {
    if include_internal {
        return value;
    }
    if let Value::Object(map) = &mut value {
        map.retain(|key, _| !INTERNAL_KEYS.contains(&key.as_str()));
    }
    value
}

fn build_payload(cleaned: Vec<Value>, is_cluster: bool, options: &JsonOptions) -> Value {
    if !options.envelope {
        return Value::Array(cleaned);
    }
    let generated_at = options
        .generated_at
        .clone()
        .unwrap_or_else(|| dates::DateTime::from_unix(dates::now_unix()).to_iso_offset());
    let mut map = serde_json::Map::new();
    map.insert("schema_version".into(), SCHEMA_VERSION.into());
    map.insert("generated_at".into(), generated_at.into());
    map.insert("count".into(), cleaned.len().into());
    map.insert("kind".into(), if is_cluster { "clusters" } else { "articles" }.into());
    map.insert(
        if is_cluster { "clusters" } else { "articles" }.into(),
        Value::Array(cleaned),
    );
    for (key, value) in &options.extra_meta {
        map.insert(key.clone(), value.clone());
    }
    Value::Object(map)
}

pub fn to_json(articles: &[Article], path: Option<&Path>, options: &JsonOptions) -> Result<String> {
    let cleaned: Vec<Value> = articles
        .iter()
        .map(|a| sanitize(article_value(a, true), options.include_internal))
        .collect();
    let text = serialize(&build_payload(cleaned, false, options), options.indent);
    if let Some(path) = path {
        write_output(path, &text)?;
    }
    Ok(text)
}

pub fn to_json_clusters(
    clusters: &[Cluster],
    path: Option<&Path>,
    options: &JsonOptions,
) -> Result<String> {
    let cleaned: Vec<Value> = clusters
        .iter()
        .map(|c| sanitize(cluster_value(c, true), options.include_internal))
        .collect();
    let text = serialize(&build_payload(cleaned, true, options), options.indent);
    if let Some(path) = path {
        write_output(path, &text)?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_shape_and_internal_stripping() {
        let mut a = Article::new("T", "https://x/1", "S");
        a.tier = "google".into();
        a.rank_score = Some(1.5);
        let text = to_json(&[a], None, &JsonOptions::default()).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["schema_version"], "1.0");
        assert_eq!(v["kind"], "articles");
        assert_eq!(v["count"], 1);
        let article = &v["articles"][0];
        assert!(article.get("_tier").is_none());
        assert!(article.get("_rank_score").is_some()); // not in the strip set
    }

    #[test]
    fn bare_list_without_envelope() {
        let text = to_json(&[], None, &JsonOptions { envelope: false, ..Default::default() }).unwrap();
        assert_eq!(text, "[]");
    }
}

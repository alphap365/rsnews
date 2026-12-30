//! Result exporters — mirrors `export/` in the Python package.
//!
//! Every exporter returns the serialized string and optionally writes it
//! to a path (parent directories created, like Python's `write_output`).
//! Python's single `to_*` accepts articles *or* cluster dicts; here the
//! two shapes are separate typed functions (`to_json` / `to_json_clusters`,
//! etc.) over `Article` / `process::Cluster`.

pub mod csv;
pub mod digest;
pub mod feed;
pub mod json;
pub mod jsonld;
pub mod markdown;
pub mod ndjson;
pub mod text;

use std::path::Path;

use serde_json::Value;

use crate::error::Result;
use crate::model::Article;
use crate::process::Cluster;

pub use csv::{to_csv, to_csv_clusters, CsvOptions};
pub use digest::{to_html_digest, to_html_digest_clusters};
pub use feed::{to_atom, to_json_feed, to_rss};
pub use json::{to_json, to_json_clusters, JsonOptions};
pub use jsonld::{to_jsonld, to_jsonld_clusters};
pub use markdown::{to_markdown, to_markdown_clusters, MarkdownOptions};
pub use ndjson::{to_ndjson, to_ndjson_clusters};
pub use text::{to_text, to_text_clusters};

pub(crate) fn write_output(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

pub(crate) fn serialize(value: &Value, indent: Option<usize>) -> String {
    match indent {
        None => serde_json::to_string(value).unwrap_or_default(),
        Some(2) => serde_json::to_string_pretty(value).unwrap_or_default(),
        Some(n) => {
            // Re-indent serde's 2-space pretty output to n spaces.
            let pretty = serde_json::to_string_pretty(value).unwrap_or_default();
            pretty
                .lines()
                .map(|line| {
                    let leading = line.len() - line.trim_start_matches(' ').len();
                    if leading == 0 {
                        line.to_string()
                    } else {
                        format!("{}{}", " ".repeat(leading / 2 * n), &line[leading..])
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

/// Strip top-level underscore-prefixed keys (Python `clean_article`).
pub(crate) fn clean_top_level(mut value: Value, include_internal: bool) -> Value {
    if include_internal {
        return value;
    }
    if let Value::Object(map) = &mut value {
        map.retain(|key, _| !key.starts_with('_'));
    }
    value
}

pub(crate) fn article_value(article: &Article, include_internal: bool) -> Value {
    clean_top_level(article.to_json(), include_internal)
}

pub(crate) fn cluster_value(cluster: &Cluster, include_internal: bool) -> Value {
    let mut value = cluster.to_value();
    if !include_internal {
        if let Value::Object(map) = &mut value {
            if let Some(rep) = map.get_mut("representative") {
                let cleaned = clean_top_level(rep.take(), false);
                *rep = cleaned;
            }
            if let Some(articles) = map.get_mut("articles").and_then(Value::as_array_mut) {
                for article in articles.iter_mut() {
                    let cleaned = clean_top_level(article.take(), false);
                    *article = cleaned;
                }
            }
        }
    }
    value
}

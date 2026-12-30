//! NDJSON / JSON Lines exports (one JSON record per line) for streaming
//! pipelines and data tools. Uses the same cleaned records as JSON export.

use std::path::Path;

use crate::error::Result;
use crate::model::Article;
use crate::process::Cluster;

use super::{article_value, cluster_value, write_output};

/// One cleaned article JSON record per line.
pub fn to_ndjson(
    articles: &[Article],
    path: Option<&Path>,
    include_internal: bool,
) -> Result<String> {
    let mut out = String::new();
    for article in articles {
        let value = article_value(article, include_internal);
        out.push_str(&serde_json::to_string(&value).unwrap_or_else(|_| "{}".into()));
        out.push('\n');
    }
    if let Some(path) = path {
        write_output(path, &out)?;
    }
    Ok(out)
}

/// One cleaned cluster JSON record per line.
pub fn to_ndjson_clusters(
    clusters: &[Cluster],
    path: Option<&Path>,
    include_internal: bool,
) -> Result<String> {
    let mut out = String::new();
    for cluster in clusters {
        let value = cluster_value(cluster, include_internal);
        out.push_str(&serde_json::to_string(&value).unwrap_or_else(|_| "{}".into()));
        out.push('\n');
    }
    if let Some(path) = path {
        write_output(path, &out)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ndjson_has_one_object_per_line() {
        let a = Article::new("One", "https://example.com/1", "A");
        let b = Article::new("Two", "https://example.com/2", "B");
        let out = to_ndjson(&[a, b], None, true).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2);
        let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["title"], "One");
        let second: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(second["title"], "Two");
    }
}

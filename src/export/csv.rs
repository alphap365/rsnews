//! CSV export with predictable columns; nested values JSON-encoded in
//! cells — mirrors `export/csv.py` (stdlib csv minimal quoting).

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::rsnews::error::Result;
use crate::rsnews::model::Article;
use crate::rsnews::process::Cluster;

use super::{article_value, cluster_value, write_output};

const COLUMNS: &[&str] = &[
    "cluster_id",
    "cluster_label",
    "cluster_size",
    "cluster_score",
    "cluster_first_seen",
    "cluster_last_seen",
    "title",
    "url",
    "description",
    "summary",
    "text",
    "publish_date",
    "category",
    "language",
    "source",
    "sources",
    "authors",
    "keywords",
    "top_image",
    "images",
    "videos",
    "meta",
    "similar_articles",
];

#[derive(Clone, Debug)]
pub struct CsvOptions {
    pub include_text: bool,
    pub include_internal: bool,
}

impl Default for CsvOptions {
    fn default() -> Self {
        CsvOptions { include_text: true, include_internal: false }
    }
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => if *b { "True" } else { "False" }.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn render(columns: &[String], rows: &[(Vec<String>, Vec<String>)]) -> String {
    // rows: (fixed cluster cells aligned with COLUMNS prefix handled by caller)
    let mut out = String::new();
    out.push_str(&columns.iter().map(|c| csv_escape(c)).collect::<Vec<_>>().join(","));
    out.push('\n');
    for (_, cells) in rows {
        out.push_str(&cells.iter().map(|c| csv_escape(c)).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

fn columns_for(include_text: bool, extra: &[String]) -> Vec<String> {
    let mut columns: Vec<String> = COLUMNS.iter().map(|s| s.to_string()).collect();
    if !include_text {
        columns.retain(|c| c != "text");
    }
    columns.extend(extra.iter().cloned());
    columns
}

fn row_cells(
    columns: &[String],
    cluster_cells: &[(String, String)],
    article_json: &Value,
    include_text: bool,
) -> Vec<String> {
    let cluster_map: std::collections::HashMap<&str, &str> =
        cluster_cells.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    columns
        .iter()
        .map(|col| {
            if col == "text" && !include_text {
                return String::new();
            }
            if let Some(v) = cluster_map.get(col.as_str()) {
                return (*v).to_string();
            }
            cell(article_json.get(col.as_str()))
        })
        .collect()
}

fn internal_keys(values: &[Value]) -> Vec<String> {
    let mut keys = BTreeSet::new();
    for value in values {
        if let Value::Object(map) = value {
            for key in map.keys() {
                if key.starts_with('_') {
                    keys.insert(key.clone());
                }
            }
        }
    }
    keys.into_iter().collect()
}

pub fn to_csv(articles: &[Article], path: Option<&Path>, options: &CsvOptions) -> Result<String> {
    let values: Vec<Value> =
        articles.iter().map(|a| article_value(a, options.include_internal)).collect();
    let extra = if options.include_internal { internal_keys(&values) } else { Vec::new() };
    let columns = columns_for(options.include_text, &extra);
    let rows: Vec<(Vec<String>, Vec<String>)> = values
        .iter()
        .map(|v| (Vec::new(), row_cells(&columns, &[], v, options.include_text)))
        .collect();
    let text = render(&columns, &rows);
    if let Some(path) = path {
        write_output(path, &text)?;
    }
    Ok(text)
}

pub fn to_csv_clusters(
    clusters: &[Cluster],
    path: Option<&Path>,
    options: &CsvOptions,
) -> Result<String> {
    let mut all_values: Vec<Value> = Vec::new();
    let mut rep_values: Vec<Value> = Vec::new();
    for cluster in clusters {
        all_values.push(cluster_value(cluster, options.include_internal));
        rep_values.push(article_value(&cluster.representative, options.include_internal));
    }
    let extra = if options.include_internal {
        let mut keys = internal_keys(&all_values);
        keys.extend(internal_keys(&rep_values));
        keys.sort();
        keys.dedup();
        keys
    } else {
        Vec::new()
    };
    let columns = columns_for(options.include_text, &extra);
    let mut rows: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    for (cluster, rep_value) in clusters.iter().zip(&rep_values) {
        let cluster_cells: Vec<(String, String)> = vec![
            ("cluster_id".into(), cluster.id.to_string()),
            ("cluster_label".into(), cluster.label.clone()),
            ("cluster_size".into(), cluster.size.to_string()),
            ("cluster_score".into(), cluster.score.to_string()),
            ("cluster_first_seen".into(), cluster.first_seen.clone().unwrap_or_default()),
            ("cluster_last_seen".into(), cluster.last_seen.clone().unwrap_or_default()),
        ];
        rows.push((Vec::new(), row_cells(&columns, &cluster_cells, rep_value, options.include_text)));
    }
    let text = render(&columns, &rows);
    if let Some(path) = path {
        write_output(path, &text)?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_header_and_quoting() {
        let mut a = Article::new("Big, \"quoted\" title", "https://x/1", "S");
        a.description = "line1\nline2".into();
        a.authors = vec!["Jane".into()];
        let text = to_csv(&[a], None, &CsvOptions::default()).unwrap();
        let mut lines = text.lines();
        assert!(lines.next().unwrap().starts_with("cluster_id,cluster_label"));
        assert!(text.contains("\"Big, \"\"quoted\"\" title\""), "text: {text}");
        // Nested authors JSON cell is itself CSV-quoted (embedded quotes doubled).
        assert!(text.contains("[\"\"Jane\"\"]"));
    }
}

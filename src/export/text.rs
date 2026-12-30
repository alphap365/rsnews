//! Plain-text export for retrieval/LLM context — mirrors `export/text.py`.

use std::path::Path;

use crate::rsnews::error::Result;
use crate::rsnews::model::Article;
use crate::rsnews::process::Cluster;

use super::write_output;

fn article_block(article: &Article, include_text: bool, max_text_chars: Option<usize>) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("Title: {}", if article.title.is_empty() { "Untitled" } else { &article.title }));
    let published = article
        .publish_date
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&article.published);
    for (label, value) in [
        ("URL", article.url.as_str()),
        ("Published", published),
        ("Source", article.source.as_str()),
        ("Category", article.category.as_str()),
    ] {
        if !value.is_empty() {
            lines.push(format!("{label}: {value}"));
        }
    }
    if !article.sources.is_empty() {
        lines.push(format!("Sources: {}", article.sources.join(", ")));
    }
    if !article.authors.is_empty() {
        lines.push(format!("Authors: {}", article.authors.join(", ")));
    }
    if !article.keywords.is_empty() {
        lines.push(format!("Keywords: {}", article.keywords.join(", ")));
    }
    if !article.description.is_empty() {
        lines.push(format!("Description: {}", article.description));
    }
    if include_text && !article.text.is_empty() {
        let mut body = article.text.trim().to_string();
        if let Some(max) = max_text_chars {
            body = body.chars().take(max).collect();
        }
        lines.push("Article text:".into());
        lines.push(body);
    }
    if !article.similar_articles.is_empty() {
        lines.push("Related coverage:".into());
        for related in &article.similar_articles {
            let mut details = vec![if related.title.is_empty() { "Untitled".to_string() } else { related.title.clone() }];
            if !related.source.is_empty() {
                details.push(format!("source: {}", related.source));
            }
            if !related.url.is_empty() {
                details.push(format!("url: {}", related.url));
            }
            lines.push(format!("- {}", details.join(" | ")));
        }
    }
    lines.join("\n")
}

pub fn to_text(
    articles: &[Article],
    path: Option<&Path>,
    include_text: bool,
    max_text_chars: Option<usize>,
) -> Result<String> {
    let blocks: Vec<String> = articles
        .iter()
        .enumerate()
        .map(|(i, a)| format!("Article {}\n{}", i + 1, article_block(a, include_text, max_text_chars)))
        .collect();
    let text = blocks.join("\n\n---\n\n");
    if let Some(path) = path {
        write_output(path, &text)?;
    }
    Ok(text)
}

pub fn to_text_clusters(
    clusters: &[Cluster],
    path: Option<&Path>,
    include_text: bool,
    max_text_chars: Option<usize>,
) -> Result<String> {
    let blocks: Vec<String> = clusters
        .iter()
        .enumerate()
        .map(|(i, cluster)| {
            let label = if cluster.label.is_empty() {
                if cluster.representative.title.is_empty() {
                    "Untitled".to_string()
                } else {
                    cluster.representative.title.clone()
                }
            } else {
                cluster.label.clone()
            };
            let mut header = vec![
                format!("Story group {}: {}", i + 1, label),
                format!("Cluster size: {}", cluster.size),
            ];
            if !cluster.sources.is_empty() {
                header.push(format!("Sources: {}", cluster.sources.join(", ")));
            }
            if let Some(first) = &cluster.first_seen {
                header.push(format!("First seen: {first}"));
            }
            if let Some(last) = &cluster.last_seen {
                header.push(format!("Last seen: {last}"));
            }
            header.push(article_block(&cluster.representative, include_text, max_text_chars));
            header.join("\n")
        })
        .collect();
    let text = blocks.join("\n\n---\n\n");
    if let Some(path) = path {
        write_output(path, &text)?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_labeled_text() {
        let mut a = Article::new("Headline", "https://x/1", "Example");
        a.description = "A summary.".into();
        a.text = "Body text here.".into();
        let text = to_text(&[a], None, true, None).unwrap();
        assert!(text.starts_with("Article 1\nTitle: Headline"));
        assert!(text.contains("Description: A summary."));
        assert!(text.contains("Article text:\nBody text here."));
    }
}

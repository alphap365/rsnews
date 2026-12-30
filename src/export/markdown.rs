//! Markdown export — mirrors `export/markdown.py`.

use std::path::Path;

use crate::rsnews::error::Result;
use crate::rsnews::model::Article;
use crate::rsnews::process::Cluster;
use crate::rsnews::util::dates;
use crate::rsnews::util::text::is_word_char;

use super::write_output;

#[derive(Clone, Debug)]
pub struct MarkdownOptions {
    pub title: Option<String>,
    pub include_text: bool,
    pub include_summary: bool,
    pub include_metadata: bool,
    pub include_toc: bool,
    /// `Some(4000)` default like Python; text longer than this is clipped
    /// with an ellipsis marker. `None` = unlimited.
    pub max_text_chars: Option<usize>,
    pub include_all_members: bool,
    pub generated_at: Option<String>,
}

impl Default for MarkdownOptions {
    fn default() -> Self {
        MarkdownOptions {
            title: None,
            include_text: true,
            include_summary: true,
            include_metadata: true,
            include_toc: true,
            max_text_chars: Some(4000),
            include_all_members: false,
            generated_at: None,
        }
    }
}

fn slug(text: &str) -> String {
    let lowered = text.to_ascii_lowercase();
    let mut kept = String::new();
    for c in lowered.chars() {
        if is_word_char(c) || c.is_whitespace() || c == '-' {
            kept.push(c);
        }
    }
    let mut out = String::new();
    let mut last_dash = false;
    for c in kept.chars() {
        if c.is_whitespace() {
            if !out.is_empty() && !last_dash {
                out.push('-');
                last_dash = true;
            }
        } else if c == '-' {
            if !last_dash && !out.is_empty() {
                out.push('-');
                last_dash = true;
            }
        } else {
            out.push(c);
            last_dash = false;
        }
    }
    let slug = out.trim_matches('-');
    if slug.is_empty() { "section".to_string() } else { slug.to_string() }
}

fn fmt_dt(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    match dates::parse_datetime(value) {
        Some(dt) => {
            let iso = dt.to_iso_utc();
            // "YYYY-MM-DDTHH:MM:SSZ" -> "YYYY-MM-DD HH:MM UTC"
            format!("{} UTC", iso[..16].replace('T', " "))
        }
        None => value.to_string(),
    }
}

fn published_of(article: &Article) -> &str {
    article.publish_date.as_deref().filter(|s| !s.is_empty()).unwrap_or(&article.published)
}

fn article_block(
    article: &Article,
    index: Option<usize>,
    heading_level: usize,
    options: &MarkdownOptions,
) -> String {
    let title = if article.title.is_empty() { "Untitled" } else { &article.title };
    let prefix = index.map(|i| format!("{i}. ")).unwrap_or_default();
    let mut lines: Vec<String> = vec![format!("{} {prefix}{title}", "#".repeat(heading_level)), String::new()];

    if options.include_metadata {
        let mut bits: Vec<String> = Vec::new();
        if !article.sources.is_empty() {
            bits.push(format!("**Sources:** {}", article.sources.join(", ")));
        } else if !article.source.is_empty() {
            bits.push(format!("**Source:** {}", article.source));
        } else if !article.site_name.is_empty() {
            bits.push(format!("**Source:** {}", article.site_name));
        }
        let published = published_of(article);
        if !published.is_empty() {
            let formatted = fmt_dt(published);
            bits.push(format!("**Published:** {}", if formatted.is_empty() { published } else { &formatted }));
        }
        if !article.authors.is_empty() {
            bits.push(format!("**Authors:** {}", article.authors.join(", ")));
        }
        if !bits.is_empty() {
            lines.push(bits.join(" — "));
            lines.push(String::new());
        }
    }

    if options.include_summary && !article.description.trim().is_empty() {
        lines.push(format!("> {}", article.description.trim()));
        lines.push(String::new());
    }

    if options.include_text {
        let text = article.text.trim();
        if !text.is_empty() {
            let mut body = text.to_string();
            if let Some(max) = options.max_text_chars {
                if body.chars().count() > max {
                    body = format!("{} […]", body.chars().take(max).collect::<String>().trim_end());
                }
            }
            lines.push(body);
            lines.push(String::new());
        }
    }

    if !article.url.is_empty() {
        lines.push(format!("[Read original]({})", article.url));
        lines.push(String::new());
    }

    if !article.similar_articles.is_empty() {
        lines.push("**Similar coverage:**".into());
        lines.push(String::new());
        for related in &article.similar_articles {
            let related_title = if related.title.is_empty() { "Untitled" } else { &related.title };
            let related_source = if related.source.is_empty() { "Unknown source" } else { &related.source };
            if !related.url.is_empty() {
                lines.push(format!("- [{related_title}]({}) — _{related_source}_", related.url));
            } else {
                lines.push(format!("- {related_title} — _{related_source}_"));
            }
        }
        lines.push(String::new());
    }

    lines.join("\n")
}

fn cluster_block(cluster: &Cluster, index: usize, options: &MarkdownOptions) -> String {
    let label = if cluster.label.is_empty() { format!("Cluster {index}") } else { cluster.label.clone() };
    let mut lines: Vec<String> = vec![
        format!("{} {index}. {label}", "#".repeat(2)),
        String::new(),
        format!("_Cluster of {} article(s)._", cluster.size),
        String::new(),
    ];
    if !cluster.sources.is_empty() {
        lines.push(format!("**Sources:** {}", cluster.sources.join(", ")));
        lines.push(String::new());
    }
    let mut span: Vec<String> = Vec::new();
    if let Some(first) = &cluster.first_seen {
        span.push(format!("first {}", fmt_dt(first)));
    }
    if let Some(last) = &cluster.last_seen {
        span.push(format!("latest {}", fmt_dt(last)));
    }
    if !span.is_empty() {
        lines.push(format!("_Timeline: {}_", span.join(", ")));
        lines.push(String::new());
    }
    lines.push(article_block(&cluster.representative, None, 3, options));
    if options.include_all_members && cluster.size > 1 {
        lines.push(format!("{} Other reports", "#".repeat(3)));
        lines.push(String::new());
        for member in cluster.articles.iter().skip(1) {
            let title = if member.title.is_empty() { "Untitled" } else { &member.title };
            let suffix = if member.source.is_empty() {
                String::new()
            } else {
                format!(" — _{}_", member.source)
            };
            if member.url.is_empty() {
                lines.push(format!("- {title}{suffix}"));
            } else {
                lines.push(format!("- [{title}]({}){suffix}", member.url));
            }
        }
        lines.push(String::new());
    }
    lines.extend(["---".into(), String::new()]);
    lines.join("\n")
}

fn header(is_cluster: bool, count: usize, options: &MarkdownOptions) -> Vec<String> {
    let doc_title = options
        .title
        .clone()
        .unwrap_or_else(|| if is_cluster { "News Clusters" } else { "News Export" }.to_string());
    let generated = options.generated_at.clone().unwrap_or_else(|| {
        let now = dates::DateTime::from_unix(dates::now_unix()).to_iso_utc();
        format!("{} UTC", now[..16].replace('T', " "))
    });
    vec![
        format!("# {doc_title}"),
        String::new(),
        format!(
            "_Generated: {generated} — {count} {}_",
            if is_cluster { "cluster(s)" } else { "article(s)" }
        ),
        String::new(),
    ]
}

pub fn to_markdown(articles: &[Article], path: Option<&Path>, options: &MarkdownOptions) -> Result<String> {
    let mut out = header(false, articles.len(), options);
    if articles.is_empty() {
        out.push("_No items._".into());
        let md = out.join("\n");
        if let Some(path) = path {
            write_output(path, &md)?;
        }
        return Ok(md);
    }
    if options.include_toc && articles.len() > 1 {
        out.extend(["## Table of Contents".into(), String::new()]);
        for (i, article) in articles.iter().enumerate() {
            let label = if article.title.is_empty() { format!("Item {}", i + 1) } else { article.title.clone() };
            out.push(format!("{}. [{}](#{})", i + 1, label, slug(&format!("{}. {label}", i + 1))));
        }
        out.extend([String::new(), "---".into(), String::new()]);
    }
    for (i, article) in articles.iter().enumerate() {
        out.push(article_block(article, Some(i + 1), 2, options));
        out.extend(["---".into(), String::new()]);
    }
    let md = format!("{}\n", out.join("\n").trim_end());
    if let Some(path) = path {
        write_output(path, &md)?;
    }
    Ok(md)
}

pub fn to_markdown_clusters(
    clusters: &[Cluster],
    path: Option<&Path>,
    options: &MarkdownOptions,
) -> Result<String> {
    let mut out = header(true, clusters.len(), options);
    if clusters.is_empty() {
        out.push("_No items._".into());
        let md = out.join("\n");
        if let Some(path) = path {
            write_output(path, &md)?;
        }
        return Ok(md);
    }
    if options.include_toc && clusters.len() > 1 {
        out.extend(["## Table of Contents".into(), String::new()]);
        for (i, cluster) in clusters.iter().enumerate() {
            let label = if cluster.label.is_empty() { format!("Item {}", i + 1) } else { cluster.label.clone() };
            out.push(format!("{}. [{}](#{})", i + 1, label, slug(&format!("{}. {label}", i + 1))));
        }
        out.extend([String::new(), "---".into(), String::new()]);
    }
    for (i, cluster) in clusters.iter().enumerate() {
        out.push(cluster_block(cluster, i + 1, options));
    }
    let md = format!("{}\n", out.join("\n").trim_end());
    if let Some(path) = path {
        write_output(path, &md)?;
    }
    Ok(md)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_markdown_with_toc() {
        let mut a = Article::new("Big Story", "https://x/1", "Example");
        a.description = "Summary line.".into();
        a.published = "2026-08-01T10:00:00Z".into();
        let b = Article::new("Second Story", "https://x/2", "Other");
        let md = to_markdown(&[a, b], None, &MarkdownOptions::default()).unwrap();
        assert!(md.starts_with("# News Export"));
        assert!(md.contains("## Table of Contents"));
        assert!(md.contains("[Big Story](#1-big-story)"));
        assert!(md.contains("**Published:** 2026-08-01 10:00 UTC"));
        assert!(md.contains("[Read original](https://x/1)"));
        assert!(md.ends_with('\n'));
    }
}

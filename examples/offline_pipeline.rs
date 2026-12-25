//! Offline pipeline demo: dedupe → rank → cluster → summarize → export.
//! No network. Run: cargo run --example offline_pipeline

use rsnews::model::Article;
use rsnews::process::{cluster_articles, rank_articles, summarize_text, ClusterOptions};

fn article(title: &str, url: &str, source: &str, desc: &str) -> Article {
    let mut a = Article::new(title, url, source);
    a.description = desc.into();
    a.text = format!(
        "{desc} Officials said the plan would fund schools and roads across the district this year. \
         Residents welcomed the announcement at a packed town hall meeting on Tuesday evening."
    );
    a
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let articles = vec![
        article(
            "India budget 2026: key announcements",
            "https://example.com/budget?utm_source=feed",
            "Example News",
            "The finance minister presented the annual budget with tax relief for the middle class.",
        ),
        article(
            "India budget 2026 key announcements today",
            "https://daily.example/budget-2026-announcements",
            "Daily Wire",
            "Tax relief for the middle class headlined the India budget presented today.",
        ),
        article(
            "Monsoon arrives early over Kerala coast",
            "https://example.com/monsoon",
            "Weather Desk",
            "The southwest monsoon reached the Kerala coast a week ahead of schedule this year.",
        ),
    ];

    let ranked = rank_articles(articles, Some("budget tax"), "auto", None, None);
    println!("Top ranked: {} (score {:.3})", ranked[0].title, ranked[0].rank_score.unwrap_or_default());

    let clusters = cluster_articles(ranked, &ClusterOptions::default());
    println!("\nStories: {}", clusters.len());
    for cluster in &clusters {
        let story = cluster.cluster_to_article();
        println!(
            "- [{}] {} — sources: {}",
            cluster.id,
            story.title,
            cluster.sources.join(", ")
        );
        for related in &story.similar_articles {
            println!("    similar: {} ({})", related.title, related.source);
        }
    }

    let summary = summarize_text(
        "The city council approved the annual budget on Tuesday after a long debate. \
         Officials said the budget will fund schools, roads, and hospitals across the district. \
         The mayor praised the budget as a milestone for residents everywhere in the city.",
        2,
    );
    println!("\nSummary: {summary}");

    let stories: Vec<Article> = clusters.iter().map(|c| c.cluster_to_article()).collect();
    let markdown = rsnews::to_markdown(&stories, None, &rsnews::export::MarkdownOptions::default())?;
    println!("\n--- Markdown export (head) ---\n{}", markdown.lines().take(12).collect::<Vec<_>>().join("\n"));
    Ok(())
}

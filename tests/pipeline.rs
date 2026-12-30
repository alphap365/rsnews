//! Integration tests for the offline processing pipeline and exporters.

use rsnews::export::{CsvOptions, JsonOptions, MarkdownOptions};
use rsnews::model::Article;
use rsnews::process::{
    cluster_articles, dedupe_articles, rank_articles, summarize_text, summarize_with_keywords,
    ClusterOptions,
};

fn sample_article(title: &str, url: &str, source: &str, description: &str) -> Article {
    let mut article = Article::new(title, url, source);
    article.description = description.to_string();
    article.text = format!(
        "{description} Officials said the plan would fund schools and roads across the district \
         this year. Residents welcomed the announcement at a packed town hall meeting."
    );
    article
}

#[test]
fn dedupe_merges_same_normalized_url_and_unions_sources() {
    let articles = vec![
        Article::new(
            "Budget passes",
            "https://example.com/budget?utm_source=feed",
            "Example News",
        ),
        Article::new(
            "Budget passes",
            "https://example.com/budget",
            "Daily Wire",
        ),
        Article::new(
            "Monsoon arrives",
            "https://example.com/monsoon",
            "Weather Desk",
        ),
    ];

    let deduped = dedupe_articles(articles);
    assert_eq!(deduped.len(), 2);
    let merged = deduped
        .iter()
        .find(|a| a.url.contains("budget"))
        .expect("merged budget article");
    assert!(merged.source_names().iter().any(|s| s == "Example News"));
    assert!(merged.source_names().iter().any(|s| s == "Daily Wire"));
}

#[test]
fn rank_cluster_summarize_and_export_end_to_end() {
    let articles = vec![
        sample_article(
            "India budget 2026: key announcements",
            "https://example.com/budget",
            "Example News",
            "The finance minister presented the annual budget with tax relief for the middle class.",
        ),
        sample_article(
            "India budget 2026 key announcements today",
            "https://daily.example/budget-2026",
            "Daily Wire",
            "Tax relief for the middle class headlined the India budget presented today.",
        ),
        sample_article(
            "Monsoon arrives early over Kerala coast",
            "https://example.com/monsoon",
            "Weather Desk",
            "The southwest monsoon reached the Kerala coast a week ahead of schedule.",
        ),
    ];

    let ranked = rank_articles(articles, Some("budget tax"), "auto", None, None);
    assert_eq!(ranked.len(), 3);
    assert!(ranked[0].rank_score.unwrap_or_default() > 0.0);

    let clusters = cluster_articles(ranked, &ClusterOptions::default());
    assert_eq!(clusters.len(), 2);
    let budget = clusters
        .iter()
        .find(|c| c.representative.title.contains("budget"))
        .expect("budget cluster");
    assert_eq!(budget.size, 2);

    let summary = summarize_text(
        "The city council approved the annual budget on Tuesday after a long debate. \
         Officials said the budget will fund schools, roads, and hospitals across the district. \
         The mayor praised the budget as a milestone for residents.",
        2,
    );
    assert!(!summary.trim().is_empty());

    let with_keywords = summarize_with_keywords(
        "Climate policy dominated the summit. Leaders debated emissions targets and funding. \
         Climate scientists welcomed the emissions plan.",
        2,
        5,
    );
    assert!(!with_keywords.keywords.is_empty());
    assert!(with_keywords.coverage > 0.0);

    let stories: Vec<Article> = clusters.iter().map(|c| c.cluster_to_article()).collect();
    let json = rsnews::to_json(&stories, None, &JsonOptions::default()).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["schema_version"], "1.0");
    assert_eq!(parsed["articles"].as_array().unwrap().len(), 2);

    let markdown =
        rsnews::to_markdown(&stories, None, &MarkdownOptions::default()).unwrap();
    assert!(markdown.contains("India budget 2026"));

    let csv = rsnews::to_csv(&stories, None, &CsvOptions::default()).unwrap();
    assert!(csv.lines().next().unwrap().contains("title"));

    let jsonld = rsnews::to_jsonld(&stories, None).unwrap();
    assert!(jsonld.contains("@context"));

    let text = rsnews::to_text(&stories, None, false, Some(200)).unwrap();
    assert!(text.contains("India budget 2026"));
}

#[test]
fn article_json_round_trip_preserves_core_fields() {
    let mut article = Article::new("Round trip", "https://example.com/a", "Example");
    article
        .authors
        .push("Jane Doe".to_string());
    article.keywords.push("climate".to_string());

    let json = article.to_json();
    let restored = Article::from_json(&json);
    assert_eq!(restored.title, article.title);
    assert_eq!(restored.url, article.url);
    assert_eq!(restored.authors, article.authors);
    assert_eq!(restored.keywords, article.keywords);
}

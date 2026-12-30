//! Offline pipeline benchmark: dedupe, then rank, then cluster.
//!
//! With no argument it processes 300 generated articles, so a bare
//! `cargo bench` works. Pass a JSON file (same shape as `--save` output)
//! to benchmark a real dataset:
//!
//! ```text
//! cargo bench --bench pipeline -- <articles.json> [iterations]
//! ```

use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

use rsnews::model::Article;
use rsnews::process::{ClusterOptions, cluster_articles, dedupe_articles, rank_articles};

fn sample_articles() -> Vec<Article> {
    let topics = [
        ("Council approves budget", "council budget debate vote"),
        ("Climate talks resume", "climate emissions talks officials"),
        ("Markets rally on jobs report", "markets jobs economy stocks"),
        ("Monsoon arrives early", "monsoon rain weather forecast"),
        ("Team wins championship final", "championship final match goal"),
    ];
    let sources = ["Example Wire", "Daily Post", "News Today", "Press Agency"];
    (0..300)
        .map(|i| {
            let (head, keywords) = topics[i % topics.len()];
            let mut article = Article::new(
                format!("{head} - report {i}"),
                format!("https://example.com/news/{i}"),
                sources[i % sources.len()],
            );
            article.description = format!("{keywords}: detailed coverage in story {i}.");
            article.text = format!(
                "{head}. Officials discussed {keywords} in detail for story {i}, \
                 with further developments expected later this week."
            );
            article.language = "en".into();
            article
        })
        .collect()
}

fn load_articles(path: &str) -> Result<Vec<Article>, Box<dyn std::error::Error>> {
    if !Path::new(path).exists() {
        println!("{path} not found; using 300 generated articles");
        return Ok(sample_articles());
    }
    let text = std::fs::read_to_string(path)?;
    let value: serde_json::Value = serde_json::from_str(&text)?;
    let articles: Vec<Article> = value
        .as_array()
        .ok_or("expected a JSON array of articles")?
        .iter()
        .map(Article::from_json)
        .collect();
    Ok(articles)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // cargo passes `--bench` to harness = false binaries; drop it so the
    // positional arguments line up.
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--bench") {
        args.remove(0);
    }
    let path = args.get(0).map(String::as_str).unwrap_or("articles.json");
    let iterations: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5);
    let articles = load_articles(path)?;
    println!("loaded {} articles from {path}", articles.len());

    let start = Instant::now();
    let mut last_count = 0usize;
    for _ in 0..iterations {
        let deduped = dedupe_articles(articles.clone());
        let ranked = rank_articles(deduped, Some("budget climate"), "auto", None, None);
        let clusters = cluster_articles(ranked, &ClusterOptions::default());
        last_count = clusters.len();
        black_box(&clusters);
    }
    let elapsed = start.elapsed();
    println!(
        "pipeline: {} iterations in {:?} ({:.1} ms/iter), last run {} clusters",
        iterations,
        elapsed,
        elapsed.as_secs_f64() * 1000.0 / iterations as f64,
        last_count
    );
    Ok(())
}

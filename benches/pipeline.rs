//! Offline processing benchmark: dedupe -> rank -> cluster over a JSON
//! article file, looped N times (default 5). Companion to the Python
//! benchmark in the repo docs (same dataset, same pipeline order).
//!
//! Usage: cargo run --release --example bench_pipeline -- <articles.json> [iterations]

use std::hint::black_box;
use std::time::Instant;

use rsnews::model::Article;
use rsnews::process::{cluster_articles, dedupe_articles, rank_articles, ClusterOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).map(String::as_str).unwrap_or("articles.json");
    let iterations: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    let text = std::fs::read_to_string(path)?;
    let value: serde_json::Value = serde_json::from_str(&text)?;
    let articles: Vec<Article> = value
        .as_array()
        .ok_or("expected a JSON array of articles")?
        .iter()
        .map(Article::from_json)
        .collect();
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

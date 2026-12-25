//! Extraction benchmark over a saved HTML file (offline, no fetching).
//! Usage: cargo run --release --example bench_extract -- <article.html> <url> [iterations]

use std::hint::black_box;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).map(String::as_str).unwrap_or("article.html");
    let url = args.get(2).map(String::as_str).unwrap_or("https://example.com/story");
    let iterations: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(20);
    let html = std::fs::read_to_string(path)?;

    let start = Instant::now();
    let mut last = None;
    for _ in 0..iterations {
        let extracted = rsnews::extract::extract_article(&html, Some(url));
        last = Some(extracted);
        black_box(&last);
    }
    let elapsed = start.elapsed();
    let last = last.unwrap();
    println!(
        "extract: {} iterations in {:?} ({:.2} ms/iter)",
        iterations,
        elapsed,
        elapsed.as_secs_f64() * 1000.0 / iterations as f64
    );
    println!("title: {}", last.title);
    println!("text_len: {}", last.text.chars().count());
    println!("authors: {:?}", last.authors);
    println!(
        "publish_date: {}",
        last.publish_date.as_ref().map(|d| d.to_iso_offset()).unwrap_or_default()
    );
    println!("top_image: {}", last.top_image.as_deref().unwrap_or(""));
    Ok(())
}

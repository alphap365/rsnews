//! Feed-parse benchmark: parse an RSS/Atom file N times.
//! Usage: cargo run --release --example bench_feed -- <feed.xml> [iterations]

use std::hint::black_box;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).map(String::as_str).unwrap_or("feed.xml");
    let iterations: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
    let xml = std::fs::read_to_string(path)?;
    let start = Instant::now();
    let mut count = 0usize;
    for _ in 0..iterations {
        let feed = rsnews::feeds::rss::parse_feed(&xml);
        count = feed.entries.len();
        black_box(&feed);
    }
    let elapsed = start.elapsed();
    println!(
        "feed_parse: {} iterations in {:?} ({:.2} ms/iter), {} entries",
        iterations,
        elapsed,
        elapsed.as_secs_f64() * 1000.0 / iterations as f64,
        count
    );
    Ok(())
}

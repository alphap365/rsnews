//! Feed parsing benchmark.
//!
//! With no argument it parses a generated 300-item RSS feed, so a bare
//! `cargo bench` works. Pass a file to benchmark a real one:
//!
//! ```text
//! cargo bench --bench feed -- <feed.xml> [iterations]
//! ```

use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

fn sample_feed() -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\"><channel>\n<title>Sample News</title>\n<link>https://example.com/</link>\n<description>Generated feed for benches</description>\n",
    );
    for i in 0..300 {
        xml.push_str(&format!(
            "<item><title>Story {i}: council debates budget plan</title>\
             <link>https://example.com/story-{i}</link>\
             <description>Summary text for story {i} covering the council budget debate.</description>\
             <pubDate>Mon, 01 Jun 2026 10:00:00 GMT</pubDate>\
             <source>Example Wire</source></item>\n"
        ));
    }
    xml.push_str("</channel></rss>\n");
    xml
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // cargo passes `--bench` to harness = false binaries; drop it so the
    // positional arguments line up.
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--bench") {
        args.remove(0);
    }
    let path = args.get(0).map(String::as_str).unwrap_or("feed.xml");
    let iterations: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20);
    let xml = if Path::new(path).exists() {
        std::fs::read_to_string(path)?
    } else {
        println!("{path} not found; using generated 300-item feed");
        sample_feed()
    };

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

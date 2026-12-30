//! Article extraction benchmark (offline, no fetching).
//!
//! With no argument it extracts a built-in sample page, so a bare
//! `cargo bench` works. Pass a file to benchmark a real one:
//!
//! ```text
//! cargo bench --bench extract -- <article.html> [url] [iterations]
//! ```

use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

const SAMPLE_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <title>Council approves budget after long debate - Example Wire</title>
  <meta property="og:title" content="Council approves budget after long debate">
  <meta property="og:description" content="The council voted late on Monday to approve the new budget.">
  <meta property="og:type" content="article">
</head>
<body>
  <header><nav>Home | News | Sport</nav></header>
  <article>
    <h1>Council approves budget after long debate</h1>
    <p>By Jane Doe</p>
    <p>The council voted late on Monday to approve the new budget, ending
       weeks of negotiation between the finance committee and opposition
       members who had demanded deeper cuts to departmental spending.</p>
    <p>Officials said the plan protects front-line services while finding
       savings in procurement. The finance chair told reporters the savings
       would be phased in over two years and reviewed each quarter.</p>
    <p>Opposition leaders welcomed parts of the deal but warned that road
       resurfacing funds remained below what rural districts had requested
       during the consultation rounds earlier this spring.</p>
    <p>The budget takes effect next month. A detailed breakdown is expected
       to be published alongside the minutes of Monday's meeting.</p>
  </article>
  <footer>Copyright Example Wire</footer>
</body>
</html>"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // cargo passes `--bench` to harness = false binaries; drop it so the
    // positional arguments line up.
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--bench") {
        args.remove(0);
    }
    let path = args.get(0).map(String::as_str).unwrap_or("article.html");
    let url = args.get(1).map(String::as_str).unwrap_or("https://example.com/story");
    let iterations: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
    let html = if Path::new(path).exists() {
        std::fs::read_to_string(path)?
    } else {
        println!("{path} not found; using built-in sample page");
        SAMPLE_HTML.to_string()
    };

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
        last.publish_date
            .as_ref()
            .map(|d| d.to_iso_offset())
            .unwrap_or_default()
    );
    println!("top_image: {}", last.top_image.as_deref().unwrap_or(""));
    Ok(())
}

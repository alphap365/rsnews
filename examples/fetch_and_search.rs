//! Live fetch + search demo (needs internet). Run:
//!   cargo run --example fetch_and_search

use rsnews::config::{FetchConfig, SearchConfig};
use rsnews::http::default_client;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = default_client();

    let fetch_config = FetchConfig {
        category: "tech".into(),
        discovery: rsnews::DiscoveryConfig { max_results: 3, ..Default::default() },
        ..Default::default()
    };
    let headlines = rsnews::fetch(&client, &fetch_config)?;
    println!("Tech headlines ({} stories):", headlines.len());
    for article in &headlines {
        println!("- {} ({})", article.title, article.source);
    }

    let mut search_config = SearchConfig::new("artificial intelligence");
    search_config.discovery.max_results = 3;
    let results = rsnews::search(&client, &search_config, Some("US"))?;
    println!("\nSearch results ({} stories):", results.len());
    for article in &results {
        println!("- {} ({})", article.title, article.source);
    }
    Ok(())
}

//! rsnews CLI — mirrors `cli.py` in the Python package.
//!
//! Subcommands: fetch, search, extract, discover, search-site, cluster,
//! summarize, export, opml, source, watchlist, index, query, serve, tui,
//! completions, man.
//! Shared `--format/--save/--export-*` output flags work like Python's.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::{generate, Shell};
use clap_mangen::Man;
use serde_json::Value;

use rsnews::cache::{default_cache_path, FeedCache, RedbCache};
use rsnews::config::{DiscoveryConfig, FetchConfig, SearchConfig};
use rsnews::error::Result;
use rsnews::export::{CsvOptions, JsonOptions, MarkdownOptions};
use rsnews::http::default_client;
use rsnews::model::Article;
use rsnews::process::batch::BatchOptions;
use rsnews::process::cluster::{Cluster, ClusterOptions};
use rsnews::{api, export, process};

const CATEGORIES: &[&str] = &[
    "general", "business", "tech", "sports", "health", "science", "entertainment",
];

#[derive(Parser)]
#[command(name = "rsnews", version, about = "Fetch, search, and extract news articles from the command line.")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Fetch live category/location news.
    Fetch(FetchArgs),
    /// Search news by keyword (Google News).
    Search(SearchArgs),
    /// Extract a single article from a URL.
    Extract(ExtractArgs),
    /// Discover articles from a website (RSS or crawl).
    Discover(DiscoverArgs),
    /// Search a single news domain.
    #[command(name = "search-site")]
    SearchSite(SearchSiteArgs),
    /// Group related articles into story clusters (title similarity).
    Cluster(ClusterArgs),
    /// Summarize one or more article URLs, or a topic search.
    Summarize(SummarizeArgs),
    /// Re-export a saved JSON file to Markdown/JSON/JSON-LD/CSV/text.
    Export(ExportArgs),
    /// Fetch articles from every feed in an OPML subscription list file.
    Opml(OpmlArgs),
    /// Search an additional keyless source (hackernews, bluesky, arxiv, pubmed).
    Source(SourceArgs),
    /// Save, list, remove, or run named watchlists with new-article diffing.
    Watchlist(WatchlistArgs),
    /// Add saved articles from a JSON file to the persistent Tantivy index (`index` feature).
    Index(IndexArgs),
    /// Query the persistent Tantivy index (`index` feature).
    Query(QueryArgs),
    /// Start the local HTTP/JSON + SSE service (`serve` feature).
    Serve(ServeArgs),
    /// Launch the interactive terminal UI (requires `tui` feature).
    Tui(TuiArgs),
    /// Generate a shell completion script (bash, zsh, fish, powershell, elvish).
    Completions(CompletionsArgs),
    /// Generate a roff man page.
    Man,
}

#[derive(Args)]
struct ServeArgs {
    /// Interface/address to bind.
    #[arg(long = "host", default_value = "127.0.0.1")]
    host: String,
    /// TCP port to listen on.
    #[arg(long = "port", default_value_t = 8787)]
    port: u16,
}

#[derive(Args)]
struct IndexArgs {
    /// Saved JSON file of articles (array, or object with `articles`/`clusters`).
    input: String,
    /// Index directory (default: `$RSNEWS_INDEX_DIR` or `<cache dir>/index`).
    #[arg(long = "dir", value_name = "DIR")]
    dir: Option<String>,
}

#[derive(Args)]
struct QueryArgs {
    /// Full-text query (terms, phrases in quotes, boolean operators).
    query: String,
    /// Index directory (default: `$RSNEWS_INDEX_DIR` or `<cache dir>/index`).
    #[arg(long = "dir", value_name = "DIR")]
    dir: Option<String>,
    #[arg(long = "limit", default_value_t = 20)]
    limit: usize,
    /// Filter by exact source name.
    #[arg(long = "source")]
    source: Option<String>,
    /// Filter by language code.
    #[arg(long = "language")]
    language: Option<String>,
    /// Filter by category.
    #[arg(long = "category")]
    category: Option<String>,
    /// Inclusive lower publish date bound (YYYY-MM-DD).
    #[arg(long = "from", value_name = "YYYY-MM-DD")]
    from_date: Option<String>,
    /// Inclusive upper publish date bound (YYYY-MM-DD).
    #[arg(long = "to", value_name = "YYYY-MM-DD")]
    to_date: Option<String>,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct WatchlistArgs {
    #[command(subcommand)]
    action: WatchlistAction,
}

#[derive(Subcommand)]
enum WatchlistAction {
    /// Save (or replace) a watchlist.
    Add(WatchlistAddArgs),
    /// List saved watchlist names.
    List,
    /// Delete a watchlist and its seen-article state.
    Remove(WatchlistRemoveArgs),
    /// Run a watchlist and print only articles not seen on previous runs.
    Run(WatchlistRunArgs),
}

#[derive(Args)]
struct WatchlistAddArgs {
    /// Watchlist name.
    name: String,
    /// Keyword query (optional when --category is given).
    query: Option<String>,
    /// Additional keyless source: hackernews, bluesky, arxiv, pubmed.
    #[arg(long = "source")]
    source: Option<String>,
    /// Category feed for fetch-style watchlists (query omitted).
    #[arg(long = "category", value_parser = clap::builder::PossibleValuesParser::new(CATEGORIES))]
    category: Option<String>,
    #[arg(long = "language")]
    language: Option<String>,
    #[arg(long = "country")]
    country: Option<String>,
    #[arg(long = "mode", value_parser = ["any", "all", "exact_phrase"], default_value = "any")]
    mode: String,
    #[arg(long = "limit", default_value_t = 20)]
    limit: usize,
}

#[derive(Args)]
struct WatchlistRemoveArgs {
    /// Watchlist name.
    name: String,
}

#[derive(Args)]
struct WatchlistRunArgs {
    /// Watchlist name.
    name: String,
    /// Include already-seen articles as well as new ones.
    #[arg(long = "all")]
    all: bool,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct CompletionsArgs {
    /// Shell to generate completions for.
    #[arg(value_parser = ["bash", "zsh", "fish", "powershell", "elvish"])]
    shell: String,
}

#[derive(Args, Clone, Default)]
struct OutputArgs {
    /// Output style: pretty (default) or json.
    #[arg(long = "format")]
    format: Option<String>,
    /// Also write the raw JSON result to FILE (includes internal keys).
    #[arg(long = "save", value_name = "FILE")]
    save: Option<String>,
    /// Write a clean Markdown export to FILE.
    #[arg(long = "export-md", value_name = "FILE")]
    export_md: Option<String>,
    /// Write a clean, schema-versioned JSON export to FILE.
    #[arg(long = "export-json", value_name = "FILE")]
    export_json: Option<String>,
    /// Write Schema.org JSON-LD to FILE.
    #[arg(long = "export-jsonld", value_name = "FILE")]
    export_jsonld: Option<String>,
    /// Write structured CSV to FILE.
    #[arg(long = "export-csv", value_name = "FILE")]
    export_csv: Option<String>,
    /// Write labeled plain-text context to FILE.
    #[arg(long = "export-text", value_name = "FILE")]
    export_text: Option<String>,
    /// Write an RSS 2.0 feed to FILE.
    #[arg(long = "export-rss", value_name = "FILE")]
    export_rss: Option<String>,
    /// Write an Atom 1.0 feed to FILE.
    #[arg(long = "export-atom", value_name = "FILE")]
    export_atom: Option<String>,
    /// Write a JSON Feed 1.1 document to FILE.
    #[arg(long = "export-jsonfeed", value_name = "FILE")]
    export_jsonfeed: Option<String>,
    /// Write a self-contained HTML digest to FILE.
    #[arg(long = "export-html", value_name = "FILE")]
    export_html: Option<String>,
    /// Write NDJSON (one JSON article per line) to FILE.
    #[arg(long = "export-ndjson", value_name = "FILE")]
    export_ndjson: Option<String>,
    /// Document/feed title for Markdown, feed, and HTML exports.
    #[arg(long = "export-title", value_name = "TITLE")]
    export_title: Option<String>,
    /// Markdown export: include every cluster member, not just representatives.
    #[arg(long = "export-all-members")]
    export_all_members: bool,
}

#[derive(Args, Clone, Default)]
struct FilterArgs {
    /// Comma-separated domains to keep, e.g. bbc.com,reuters.com.
    #[arg(long = "whitelist", value_name = "DOMAINS")]
    whitelist: Option<String>,
    /// Comma-separated domains to drop.
    #[arg(long = "blacklist", value_name = "DOMAINS")]
    blacklist: Option<String>,
    /// Topic filter (comma-separated).
    #[arg(long = "topic", value_name = "TERMS")]
    topic: Option<String>,
    /// How --topic terms combine.
    #[arg(long = "topic-mode", value_parser = ["any", "all", "exact_phrase"], default_value = "any")]
    topic_mode: String,
    /// Drop near-duplicate articles using SimHash over title + body.
    #[arg(long = "near-dedupe")]
    near_dedupe: bool,
}

#[derive(Args, Clone, Default)]
struct RankArgs {
    /// Re-rank results by relevance to this query.
    #[arg(long = "rank-query", value_name = "QUERY")]
    rank_query: Option<String>,
    /// Ranking backend (auto = bm25 > tfidf).
    #[arg(long = "rank-method", value_parser = ["auto", "bm25", "tfidf", "basic"], default_value = "auto")]
    rank_method: String,
}

#[derive(Args, Clone, Default)]
struct ContentArgs {
    /// Crawl+extract full text for each result.
    #[arg(long = "full-content")]
    full_content: bool,
}

#[derive(Args)]
struct FetchArgs {
    #[arg(long = "category", value_parser = clap::builder::PossibleValuesParser::new(CATEGORIES))]
    category: Option<String>,
    /// Country/region code, e.g. us, in.
    #[arg(long = "location")]
    location: Option<String>,
    #[arg(long = "limit", default_value_t = 10)]
    limit: usize,
    /// ISO 639-1 language code, e.g. en.
    #[arg(long = "language")]
    language: Option<String>,
    #[arg(long = "sort", value_parser = ["date", "relevance", "popularity"])]
    sort: Option<String>,
    /// Recency window (day/week/month).
    #[arg(long = "time-limit", default_value = "d")]
    time_limit: String,
    #[command(flatten)]
    content: ContentArgs,
    #[command(flatten)]
    filter: FilterArgs,
    #[command(flatten)]
    rank: RankArgs,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct SearchArgs {
    /// Search terms.
    query: String,
    #[arg(long = "mode", value_parser = ["any", "all", "exact_phrase"], default_value = "any")]
    mode: String,
    /// Comma-separated terms to exclude.
    #[arg(long = "exclude", value_name = "TERMS")]
    exclude: Option<String>,
    #[arg(long = "limit", default_value_t = 10)]
    limit: usize,
    /// ISO 639-1 language code.
    #[arg(long = "language")]
    language: Option<String>,
    #[arg(long = "sort", value_parser = ["date", "relevance"])]
    sort: Option<String>,
    /// Recency window; ignored if --start-date/--end-date is given.
    #[arg(long = "time-limit", default_value = "d")]
    time_limit: String,
    /// Custom date range start (inclusive), YYYY-MM-DD.
    #[arg(long = "start-date", value_name = "YYYY-MM-DD")]
    start_date: Option<String>,
    /// Custom date range end (inclusive), YYYY-MM-DD.
    #[arg(long = "end-date", value_name = "YYYY-MM-DD")]
    end_date: Option<String>,
    /// ISO 3166-1 alpha-2 region code, e.g. us, in, gb.
    #[arg(long = "country", value_name = "CC")]
    country: Option<String>,
    /// Live refresh: poll every SECONDS (>=5) and print only newly-seen articles.
    #[arg(long = "stream", value_name = "SECONDS")]
    stream: Option<u64>,
    #[command(flatten)]
    content: ContentArgs,
    #[command(flatten)]
    filter: FilterArgs,
    #[command(flatten)]
    rank: RankArgs,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct ExtractArgs {
    /// Article URL.
    url: String,
    /// Timeout in seconds.
    #[arg(long = "timeout", default_value_t = 15)]
    timeout: u64,
    /// Declarative site rules JSON file (CSS selectors per field).
    #[arg(long = "rules", value_name = "FILE")]
    rules: Option<String>,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct DiscoverArgs {
    /// Website URL (homepage or section page).
    url: String,
    #[arg(long = "limit", default_value_t = 10)]
    limit: usize,
    /// Crawl page budget (default: auto).
    #[arg(long = "max-pages")]
    max_pages: Option<usize>,
    /// Crawl link-hop depth (default: auto).
    #[arg(long = "max-depth")]
    max_depth: Option<usize>,
    /// Use headless-browser crawling (falls back to plain HTTP).
    /// Skip RSS discovery and crawl directly.
    #[arg(long = "no-rss")]
    no_rss: bool,
    /// Enrich RSS-path results with full text.
    #[arg(long = "full-content")]
    full_content: bool,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct SearchSiteArgs {
    /// Search terms.
    keyword: String,
    /// Domain to search within, e.g. reuters.com.
    domain: String,
    #[arg(long = "limit", default_value_t = 10)]
    limit: usize,
    #[arg(long = "mode", value_parser = ["any", "all", "exact_phrase"], default_value = "any")]
    mode: String,
    /// ISO 639-1 language code.
    #[arg(long = "language")]
    language: Option<String>,
    /// Topic filter (comma-separated).
    #[arg(long = "topic", value_name = "TERMS")]
    topic: Option<String>,
    #[arg(long = "topic-mode", value_parser = ["any", "all", "exact_phrase"], default_value = "any")]
    topic_mode: String,
    #[command(flatten)]
    content: ContentArgs,
    #[command(flatten)]
    rank: RankArgs,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct ClusterArgs {
    /// Keyword search to source articles.
    #[arg(long = "query")]
    query: Option<String>,
    /// Category feed to source articles.
    #[arg(long = "category", value_parser = clap::builder::PossibleValuesParser::new(CATEGORIES))]
    category: Option<String>,
    /// Region code for --category, e.g. us, in.
    #[arg(long = "location")]
    location: Option<String>,
    /// Max source articles before clustering.
    #[arg(long = "limit", default_value_t = 30)]
    limit: usize,
    /// Title similarity cutoff 0..1 (higher = tighter).
    #[arg(long = "threshold", default_value_t = 0.75)]
    threshold: f64,
    #[arg(long = "min-cluster-size", default_value_t = 1)]
    min_cluster_size: usize,
    /// Only keep clusters with 2+ articles.
    #[arg(long = "drop-singletons")]
    drop_singletons: bool,
    #[arg(long = "sort-clusters", value_parser = ["score", "size", "date"], default_value = "score")]
    sort_clusters: String,
    #[arg(long = "language")]
    language: Option<String>,
    #[arg(long = "time-limit", value_parser = ["d", "w", "m"], default_value = "d")]
    time_limit: String,
    /// Topic filter (comma-separated).
    #[arg(long = "topic", value_name = "TERMS")]
    topic: Option<String>,
    #[arg(long = "topic-mode", value_parser = ["any", "all", "exact_phrase"], default_value = "any")]
    topic_mode: String,
    #[arg(long = "rank-query", value_name = "QUERY")]
    rank_query: Option<String>,
    #[arg(long = "rank-method", value_parser = ["auto", "bm25", "tfidf", "basic"], default_value = "auto")]
    rank_method: String,
    #[arg(long = "whitelist", value_name = "DOMAINS")]
    whitelist: Option<String>,
    #[arg(long = "blacklist", value_name = "DOMAINS")]
    blacklist: Option<String>,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct SummarizeArgs {
    /// Article URLs to summarize.
    urls: Vec<String>,
    /// Instead of URLs, search this topic and summarize the results.
    #[arg(long = "query")]
    query: Option<String>,
    /// Result limit when using --query.
    #[arg(long = "limit", default_value_t = 10)]
    limit: usize,
    /// Sentences per summary.
    #[arg(long = "sentences", default_value_t = 3)]
    sentences: usize,
    /// Concurrent fetch/extract threads.
    #[arg(long = "workers", default_value_t = 5)]
    workers: usize,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct ExportArgs {
    /// Input JSON file.
    input: String,
    /// Write Markdown to FILE.
    #[arg(long = "md", value_name = "FILE")]
    md: Option<String>,
    /// Write clean JSON to FILE.
    #[arg(long = "json", value_name = "FILE")]
    json: Option<String>,
    /// Write Schema.org JSON-LD to FILE.
    #[arg(long = "jsonld", value_name = "FILE")]
    jsonld: Option<String>,
    /// Write structured CSV to FILE.
    #[arg(long = "csv", value_name = "FILE")]
    csv: Option<String>,
    /// Write labeled plain text to FILE.
    #[arg(long = "text", value_name = "FILE")]
    text: Option<String>,
    /// Write an RSS 2.0 feed to FILE.
    #[arg(long = "rss", value_name = "FILE")]
    rss: Option<String>,
    /// Write an Atom 1.0 feed to FILE.
    #[arg(long = "atom", value_name = "FILE")]
    atom: Option<String>,
    /// Write a JSON Feed 1.1 document to FILE.
    #[arg(long = "jsonfeed", value_name = "FILE")]
    jsonfeed: Option<String>,
    /// Write a self-contained HTML digest to FILE.
    #[arg(long = "html", value_name = "FILE")]
    html: Option<String>,
    /// Write NDJSON (one JSON record per line) to FILE.
    #[arg(long = "ndjson", value_name = "FILE")]
    ndjson: Option<String>,
    /// Document/feed title for Markdown, feed, and HTML exports.
    #[arg(long = "title")]
    title: Option<String>,
    /// Markdown: include all cluster members, not just representatives.
    #[arg(long = "all-members")]
    all_members: bool,
}


#[derive(Args)]
struct OpmlArgs {
    /// OPML subscription-list file to read.
    input: String,
    /// Max articles per feed.
    #[arg(long = "per-feed", default_value_t = 10)]
    per_feed: usize,
    /// overall result limit.
    #[arg(long = "limit", default_value_t = 20)]
    limit: usize,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct SourceArgs {
    /// Source name.
    #[arg(value_parser = ["hackernews", "bluesky", "arxiv", "pubmed"])]
    source: String,
    /// Search query.
    query: String,
    #[arg(long = "limit", default_value_t = 10)]
    limit: usize,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct TuiArgs {
    /// Optional saved JSON file of articles to browse offline.
    input: Option<String>,
    #[arg(long = "category", value_parser = clap::builder::PossibleValuesParser::new(CATEGORIES))]
    category: Option<String>,
    /// Initial ISO 639-1 language code.
    #[arg(long = "language")]
    language: Option<String>,
    #[arg(long = "sort", value_parser = ["date", "relevance"])]
    sort: Option<String>,
}

// ---- user config defaults (~/.config/open-news/config.json) ----

fn user_config() -> Value {
    let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    else {
        return Value::Null;
    };
    let path = home.join(".config").join("open-news").join("config.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

fn cfg_str<'a>(config: &'a Value, key: &str) -> Option<&'a str> {
    config.get(key).and_then(Value::as_str)
}

fn csv_list(value: Option<&str>) -> Option<Vec<String>> {
    value.map(|v| {
        v.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
    })
}

// ---- output rendering (plain, no color) ----

fn pretty_json(value: &Value) {
    println!("{}", serde_json::to_string_pretty(value).unwrap_or_default());
}

fn save_json(value: &Value, path: &str) -> Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap_or_default())?;
    eprintln!("Saved to {path}");
    Ok(())
}

fn articles_value(articles: &[Article]) -> Value {
    Value::Array(articles.iter().map(Article::to_json).collect())
}

fn print_articles_pretty(articles: &[Article]) {
    if articles.is_empty() {
        println!("No articles found.");
        return;
    }
    for (i, a) in articles.iter().enumerate() {
        let title = if a.title.is_empty() { "Untitled" } else { &a.title };
        let mut sources = a.sources.clone();
        if sources.is_empty() && !a.source.is_empty() {
            sources = vec![a.source.clone()];
        }
        println!("[{}] {}", i + 1, title);
        let date = if !a.published.is_empty() { &a.published } else { a.publish_date.as_deref().unwrap_or("") };
        let sources_joined = sources.join(", ");
        let meta: Vec<&str> = [sources_joined.as_str(), date].into_iter().filter(|s| !s.is_empty()).collect();
        if !meta.is_empty() {
            println!("    {}", meta.join(" | "));
        }
        println!("    {}", a.url);
        if !a.similar_articles.is_empty() {
            println!("    Similar coverage:");
            for related in a.similar_articles.iter().take(5) {
                let rsource = if related.source.is_empty() { "Unknown source" } else { &related.source };
                let rtitle = if related.title.is_empty() { "Untitled" } else { &related.title };
                println!("      {rsource}: {rtitle} {}", related.url);
            }
            if a.similar_articles.len() > 5 {
                println!("      +{} more reports", a.similar_articles.len() - 5);
            }
        }
    }
    println!("\n{} article(s).", articles.len());
}

fn print_article_pretty(article: &Article) {
    let title = if article.title.is_empty() { "Untitled" } else { &article.title };
    println!("{title}");
    println!("{}", "-".repeat(title.chars().count().clamp(20, 70)));
    let date = article.publish_date.as_deref().unwrap_or("");
    if !article.source.is_empty() || !date.is_empty() {
        println!("{}  {}", article.source, date);
    }
    if !article.authors.is_empty() {
        println!("By: {}", article.authors.join(", "));
    }
    println!("URL: {}", article.url);
    let text = article.text.trim();
    if !text.is_empty() {
        println!();
        let truncated: String = text.chars().take(2000).collect();
        println!("{truncated}");
        if text.chars().count() > 2000 {
            println!("\n[truncated — full text in JSON/--save output]");
        }
    } else {
        println!("\nNo article text extracted from this URL.");
    }
}

fn print_summaries_pretty(results: &[process::BatchResult]) {
    let ok: Vec<_> = results.iter().filter(|r| r.status == "success").collect();
    let failed: Vec<_> = results.iter().filter(|r| r.status != "success").collect();
    for r in &ok {
        let title = if r.title.is_empty() { r.url.as_str() } else { &r.title };
        println!("{title}");
        println!("  {}", r.summary);
        println!("  {}", r.url);
    }
    if !failed.is_empty() {
        println!("{} failed:", failed.len());
        for r in &failed {
            println!("  {} — {}", r.url, r.error.as_deref().unwrap_or("unknown error"));
        }
    }
    println!("{}/{} succeeded.", ok.len(), results.len());
}

fn print_clusters_pretty(clusters: &[Cluster]) {
    if clusters.is_empty() {
        println!("No clusters found.");
        return;
    }
    for cluster in clusters {
        let label = if cluster.label.is_empty() { format!("Cluster {}", cluster.id) } else { cluster.label.clone() };
        println!("[{}] {}  ({} article(s))", cluster.id, label, cluster.size);
        if !cluster.sources.is_empty() {
            let shown = cluster.sources.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            let more = if cluster.sources.len() > 5 { format!(" +{}", cluster.sources.len() - 5) } else { String::new() };
            println!("    Sources: {shown}{more}");
        }
        if !cluster.representative.url.is_empty() {
            println!("    {}", cluster.representative.url);
        }
    }
    println!("\n{} cluster(s).", clusters.len());
}

fn format_of(output: &OutputArgs, config: &Value) -> String {
    output
        .format
        .clone()
        .or_else(|| cfg_str(config, "format").map(str::to_string))
        .unwrap_or_else(|| "pretty".into())
}

fn export_title(output: &OutputArgs) -> String {
    output
        .export_title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "rsnews digest".into())
}

fn run_exports_articles(articles: &[Article], output: &OutputArgs) -> Result<()> {
    let title = export_title(output);
    if let Some(path) = &output.export_md {
        let opts = MarkdownOptions {
            title: output.export_title.clone(),
            include_all_members: output.export_all_members,
            ..Default::default()
        };
        export::to_markdown(articles, Some(Path::new(path)), &opts)?;
        eprintln!("Markdown export written to {path}");
    }
    if let Some(path) = &output.export_json {
        export::to_json(articles, Some(Path::new(path)), &JsonOptions::default())?;
        eprintln!("JSON export written to {path}");
    }
    if let Some(path) = &output.export_jsonld {
        export::to_jsonld(articles, Some(Path::new(path)))?;
        eprintln!("JSON-LD export written to {path}");
    }
    if let Some(path) = &output.export_csv {
        export::to_csv(articles, Some(Path::new(path)), &CsvOptions::default())?;
        eprintln!("CSV export written to {path}");
    }
    if let Some(path) = &output.export_text {
        export::to_text(articles, Some(Path::new(path)), true, None)?;
        eprintln!("Text export written to {path}");
    }
    if let Some(path) = &output.export_rss {
        export::to_rss(articles, Some(Path::new(path)), &title)?;
        eprintln!("RSS feed written to {path}");
    }
    if let Some(path) = &output.export_atom {
        export::to_atom(articles, Some(Path::new(path)), &title)?;
        eprintln!("Atom feed written to {path}");
    }
    if let Some(path) = &output.export_jsonfeed {
        export::to_json_feed(articles, Some(Path::new(path)), &title)?;
        eprintln!("JSON Feed written to {path}");
    }
    if let Some(path) = &output.export_html {
        export::to_html_digest(articles, Some(Path::new(path)), &title)?;
        eprintln!("HTML digest written to {path}");
    }
    if let Some(path) = &output.export_ndjson {
        export::to_ndjson(articles, Some(Path::new(path)), false)?;
        eprintln!("NDJSON export written to {path}");
    }
    Ok(())
}

fn run_exports_clusters(clusters: &[Cluster], output: &OutputArgs) -> Result<()> {
    let title = export_title(output);
    if let Some(path) = &output.export_md {
        let opts = MarkdownOptions {
            title: output.export_title.clone(),
            include_all_members: output.export_all_members,
            ..Default::default()
        };
        export::to_markdown_clusters(clusters, Some(Path::new(path)), &opts)?;
        eprintln!("Markdown export written to {path}");
    }
    if let Some(path) = &output.export_json {
        export::to_json_clusters(clusters, Some(Path::new(path)), &JsonOptions::default())?;
        eprintln!("JSON export written to {path}");
    }
    if let Some(path) = &output.export_jsonld {
        export::to_jsonld_clusters(clusters, Some(Path::new(path)))?;
        eprintln!("JSON-LD export written to {path}");
    }
    if let Some(path) = &output.export_csv {
        export::to_csv_clusters(clusters, Some(Path::new(path)), &CsvOptions::default())?;
        eprintln!("CSV export written to {path}");
    }
    if let Some(path) = &output.export_text {
        export::to_text_clusters(clusters, Some(Path::new(path)), true, None)?;
        eprintln!("Text export written to {path}");
    }
    let representatives: Vec<Article> = clusters
        .iter()
        .map(|c| c.cluster_to_article())
        .collect();
    if let Some(path) = &output.export_rss {
        export::to_rss(&representatives, Some(Path::new(path)), &title)?;
        eprintln!("RSS feed written to {path}");
    }
    if let Some(path) = &output.export_atom {
        export::to_atom(&representatives, Some(Path::new(path)), &title)?;
        eprintln!("Atom feed written to {path}");
    }
    if let Some(path) = &output.export_jsonfeed {
        export::to_json_feed(&representatives, Some(Path::new(path)), &title)?;
        eprintln!("JSON Feed written to {path}");
    }
    if let Some(path) = &output.export_html {
        export::to_html_digest_clusters(clusters, Some(Path::new(path)), &title)?;
        eprintln!("HTML digest written to {path}");
    }
    if let Some(path) = &output.export_ndjson {
        export::to_ndjson_clusters(clusters, Some(Path::new(path)), false)?;
        eprintln!("NDJSON export written to {path}");
    }
    Ok(())
}

fn emit_articles(articles: &[Article], output: &OutputArgs, config: &Value) -> Result<()> {
    let value = articles_value(articles);
    if let Some(save) = &output.save {
        save_json(&value, save)?;
    }
    if format_of(output, config) == "json" {
        pretty_json(&value);
    } else {
        print_articles_pretty(articles);
    }
    run_exports_articles(articles, output)
}

fn emit_clusters(clusters: &[Cluster], output: &OutputArgs, config: &Value) -> Result<()> {
    let value = Value::Array(clusters.iter().map(Cluster::to_value).collect());
    if let Some(save) = &output.save {
        save_json(&value, save)?;
    }
    if format_of(output, config) == "json" {
        pretty_json(&value);
    } else {
        print_clusters_pretty(clusters);
    }
    run_exports_clusters(clusters, output)
}

fn emit_summaries(results: &[process::BatchResult], output: &OutputArgs, config: &Value) -> Result<()> {
    let value = Value::Array(results.iter().map(process::BatchResult::to_value).collect());
    if let Some(save) = &output.save {
        save_json(&value, save)?;
    }
    if format_of(output, config) == "json" {
        pretty_json(&value);
    } else {
        print_summaries_pretty(results);
    }
    Ok(())
}

fn apply_post_processing(
    articles: Vec<Article>,
    topic: Option<&str>,
    topic_mode: &str,
    rank_query: Option<&str>,
    rank_method: &str,
) -> Vec<Article> {
    let mut out = articles;
    if let Some(topic) = topic {
        out = process::filter_articles(
            out,
            &process::FilterOptions {
                topic: Some(process::token_filter::topic_terms(topic)),
                topic_mode: topic_mode.to_string(),
                ..Default::default()
            },
        );
    }
    if let Some(rank_query) = rank_query {
        out = process::rank_articles(out, Some(rank_query), rank_method, None, None);
    }
    out
}

fn maybe_near_dedupe(articles: Vec<Article>, enabled: bool) -> Vec<Article> {
    if enabled {
        process::dedupe_articles_near(articles, &process::NearDedupeOptions::default())
    } else {
        articles
    }
}

fn discovery(args_limit: usize, language: Option<String>, filter: &FilterArgs, content: &ContentArgs) -> DiscoveryConfig {
    DiscoveryConfig {
        max_results: args_limit,
        language,
        whitelist: csv_list(filter.whitelist.as_deref()),
        blacklist: csv_list(filter.blacklist.as_deref()),
        full_content: content.full_content,
        ..Default::default()
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let Some(command) = cli.command else {
        let _ = Cli::command().print_help();
        println!();
        return Ok(());
    };
    let user_cfg = user_config();
    let cache = cli_cache();
    let client = Arc::new(match &cache {
        Some(cache) => default_client().with_cache(cache.clone()),
        None => default_client(),
    });

    match command {
        Command::Fetch(args) => {
            let category = args
                .category
                .clone()
                .or_else(|| cfg_str(&user_cfg, "category").map(str::to_string))
                .unwrap_or_else(|| "general".into());
            let sort_by = args
                .sort
                .clone()
                .or_else(|| cfg_str(&user_cfg, "sort_by").map(str::to_string))
                .unwrap_or_else(|| "date".into());
            let language = args
                .language
                .clone()
                .or_else(|| cfg_str(&user_cfg, "language").map(str::to_string));
            let mut discovery = discovery(args.limit, language, &args.filter, &args.content);
            discovery.time_limit = args.time_limit.clone();
            let config = FetchConfig {
                discovery,
                category,
                location: args.location.clone(),
                sort_by,
                refresh_interval: None,
            };
            let results = api::fetch(&client, &config)?;
            let results = apply_post_processing(
                results,
                args.filter.topic.as_deref(),
                &args.filter.topic_mode,
                args.rank.rank_query.as_deref(),
                &args.rank.rank_method,
            );
            let results = maybe_near_dedupe(results, args.filter.near_dedupe);
            emit_articles(&results, &args.output, &user_cfg)
        }
        Command::Search(args) => {
            let language = args
                .language
                .clone()
                .or_else(|| cfg_str(&user_cfg, "language").map(str::to_string));
            let mut discovery = discovery(args.limit, language, &args.filter, &args.content);
            discovery.time_limit = args.time_limit.clone();
            let sort_by = args
                .sort
                .clone()
                .or_else(|| cfg_str(&user_cfg, "sort_by").filter(|s| ["date", "relevance"].contains(s)).map(str::to_string))
                .unwrap_or_else(|| "date".into());
            let config = SearchConfig {
                discovery: discovery.clone(),
                query: args.query.clone(),
                query_mode: args.mode.clone(),
                exclude_terms: csv_list(args.exclude.as_deref()),
                sort_by,
                start_date: args.start_date.clone(),
                end_date: args.end_date.clone(),
                refresh_interval: args.stream,
            };
            if args.stream.is_some() {
                eprintln!("Streaming search results for {:?} (Ctrl+C to stop)...", args.query);
                let stream = api::stream_search(&client, config, args.country.as_deref())?;
                for batch in stream {
                    let batch = apply_post_processing(
                        batch,
                        args.filter.topic.as_deref(),
                        &args.filter.topic_mode,
                        args.rank.rank_query.as_deref(),
                        &args.rank.rank_method,
                    );
                    let batch = maybe_near_dedupe(batch, args.filter.near_dedupe);
                    emit_articles(&batch, &args.output, &user_cfg)?;
                }
                Ok(())
            } else {
                let results = api::search(&client, &config, args.country.as_deref())?;
                let results = apply_post_processing(
                    results,
                    args.filter.topic.as_deref(),
                    &args.filter.topic_mode,
                    args.rank.rank_query.as_deref(),
                    &args.rank.rank_method,
                );
                let results = maybe_near_dedupe(results, args.filter.near_dedupe);
                emit_articles(&results, &args.output, &user_cfg)
            }
        }
        Command::Extract(args) => {
            let article: Article = match &args.rules {
                Some(path) => {
                    let rules = rsnews::extract::SiteRules::from_file(Path::new(path))?;
                    api::get_article_with_rules(&client, &args.url, args.timeout, &rules)
                }
                None => api::get_article(&client, &args.url, args.timeout),
            };
            let value = article.to_json();
            if let Some(save) = &args.output.save {
                save_json(&value, save)?;
            }
            if format_of(&args.output, &user_cfg) == "json" {
                pretty_json(&value);
            } else {
                print_article_pretty(&article);
            }
            run_exports_articles(&[article], &args.output)
        }
        Command::Discover(args) => {
            let results = api::discover_and_get(
                &client,
                &args.url,
                args.limit,
                &api::DiscoverOptions {
                    max_pages: args.max_pages,
                    max_depth: args.max_depth,
                    prefer_rss: !args.no_rss,
                    full_content: args.full_content,
                },
            );
            emit_articles(&results, &args.output, &user_cfg)
        }
        Command::SearchSite(args) => {
            let results = api::search_site(
                &client,
                &args.keyword,
                &args.domain,
                args.limit,
                &args.mode,
                args.language.as_deref(),
                args.content.full_content,
            );
            let results = apply_post_processing(
                results,
                args.topic.as_deref(),
                &args.topic_mode,
                args.rank.rank_query.as_deref(),
                &args.rank.rank_method,
            );
            emit_articles(&results, &args.output, &user_cfg)
        }
        Command::Cluster(args) => {
            let language = args
                .language
                .clone()
                .or_else(|| cfg_str(&user_cfg, "language").map(str::to_string));
            let source = if let Some(query) = &args.query {
                let mut config = SearchConfig::new(query.clone());
                config.discovery.max_results = args.limit;
                config.discovery.language = language.clone();
                config.discovery.time_limit = args.time_limit.clone();
                config.discovery.whitelist = csv_list(args.whitelist.as_deref());
                config.discovery.blacklist = csv_list(args.blacklist.as_deref());
                api::search(&client, &config, None)?
            } else if let Some(category) = &args.category {
                let config = FetchConfig {
                    discovery: DiscoveryConfig {
                        max_results: args.limit,
                        language: language.clone(),
                        time_limit: args.time_limit.clone(),
                        whitelist: csv_list(args.whitelist.as_deref()),
                        blacklist: csv_list(args.blacklist.as_deref()),
                        ..Default::default()
                    },
                    category: category.clone(),
                    location: args.location.clone(),
                    ..Default::default()
                };
                api::fetch(&client, &config)?
            } else {
                return Err(rsnews::Error::config(
                    "cluster: provide --query or --category to source articles",
                ));
            };
            let clusters = process::cluster_articles(
                source,
                &ClusterOptions {
                    threshold: args.threshold,
                    min_cluster_size: args.min_cluster_size,
                    topic: args.topic.as_deref().map(process::token_filter::topic_terms),
                    topic_mode: args.topic_mode.clone(),
                    rank_query: args.rank_query.clone(),
                    rank_method: args.rank_method.clone(),
                    sort_by: args.sort_clusters.clone(),
                    drop_singletons: args.drop_singletons,
                    ..Default::default()
                },
            );
            emit_clusters(&clusters, &args.output, &user_cfg)
        }
        Command::Summarize(args) => {
            let options = BatchOptions {
                sentence_count: args.sentences,
                max_workers: args.workers,
                ..Default::default()
            };
            let results: Vec<process::BatchResult> = if let Some(query) = &args.query {
                api::search_and_summarize(&client, query, args.limit, &options)?
                    .into_iter()
                    .map(|summary| summary.result)
                    .collect()
            } else if !args.urls.is_empty() {
                api::batch_summarize(&client, &args.urls, &options)
            } else {
                return Err(rsnews::Error::config(
                    "summarize: provide one or more URLs, or --query TOPIC",
                ));
            };
            emit_summaries(&results, &args.output, &user_cfg)
        }
        Command::Export(args) => {
            if args.md.is_none()
                && args.json.is_none()
                && args.jsonld.is_none()
                && args.csv.is_none()
                && args.text.is_none()
                && args.rss.is_none()
                && args.atom.is_none()
                && args.jsonfeed.is_none()
                && args.html.is_none()
                && args.ndjson.is_none()
            {
                return Err(rsnews::Error::config(
                    "export: provide one or more of --md, --json, --jsonld, --csv, --text, --rss, --atom, --jsonfeed, --html, --ndjson",
                ));
            }
            let text = std::fs::read_to_string(&args.input)?;
            let payload: Value = serde_json::from_str(&text)
                .map_err(|e| rsnews::Error::config(format!("invalid JSON in {}: {e}", args.input)))?;
            let (articles, clusters) = parse_export_payload(&payload);
            let output = OutputArgs {
                export_md: args.md.clone(),
                export_json: args.json.clone(),
                export_jsonld: args.jsonld.clone(),
                export_csv: args.csv.clone(),
                export_text: args.text.clone(),
                export_rss: args.rss.clone(),
                export_atom: args.atom.clone(),
                export_jsonfeed: args.jsonfeed.clone(),
                export_html: args.html.clone(),
                export_ndjson: args.ndjson.clone(),
                export_title: args.title.clone(),
                export_all_members: args.all_members,
                ..Default::default()
            };
            if let Some(clusters) = &clusters {
                run_exports_clusters(clusters, &output)?;
            } else {
                let articles = articles.unwrap_or_default();
                run_exports_articles(&articles, &output)?;
            }
            Ok(())
        }
        Command::Opml(args) => {
            let xml = std::fs::read_to_string(&args.input)?;
            let articles = api::articles_from_opml(&client, &xml, args.per_feed, args.limit);
            emit_articles(&articles, &args.output, &user_cfg)
        }
        Command::Source(args) => {
            let results = api::search_source(&client, &args.source, &args.query, args.limit)?;
            emit_articles(&results, &args.output, &user_cfg)
        }
        Command::Watchlist(args) => {
            let cache = cache.clone().ok_or_else(|| {
                rsnews::Error::config(
                    "watchlist requires the local cache (unset RSNEWS_NO_CACHE / check cache dir permissions)",
                )
            })?;
            let cache_ref: &dyn FeedCache = cache.as_ref();
            match args.action {
                WatchlistAction::Add(add) => {
                    let mut watchlist = rsnews::Watchlist::new(
                        add.name.clone(),
                        add.query.clone().unwrap_or_default(),
                    );
                    watchlist.source = add.source.clone();
                    watchlist.category = add.category.clone();
                    watchlist.language = add.language.clone();
                    watchlist.country = add.country.clone();
                    watchlist.mode = add.mode.clone();
                    watchlist.limit = add.limit;
                    rsnews::save_watchlist(cache_ref, &watchlist)?;
                    eprintln!("Saved watchlist {:?}", watchlist.name);
                    Ok(())
                }
                WatchlistAction::List => {
                    let lists = rsnews::list_watchlists(cache_ref);
                    if lists.is_empty() {
                        println!("No watchlists saved.");
                    } else {
                        for w in lists {
                            let target = match (&w.source, &w.category, w.query.as_str()) {
                                (Some(source), _, q) => format!("{source}:{q}"),
                                (None, Some(cat), "") => format!("category={cat}"),
                                (None, _, q) => q.to_string(),
                            };
                            println!("{}\t{}\t(limit {})", w.name, target, w.limit);
                        }
                    }
                    Ok(())
                }
                WatchlistAction::Remove(remove) => {
                    if rsnews::delete_watchlist(cache_ref, &remove.name)? {
                        eprintln!("Removed watchlist {:?}", remove.name);
                        Ok(())
                    } else {
                        Err(rsnews::Error::config(format!(
                            "watchlist {:?} not found",
                            remove.name
                        )))
                    }
                }
                WatchlistAction::Run(run) => {
                    let results = rsnews::run_watchlist(&client, cache_ref, &run.name, run.all)?;
                    emit_articles(&results, &run.output, &user_cfg)
                }
            }
        }
        Command::Index(args) => {
            #[cfg(feature = "index")]
            {
                let dir = args
                    .dir
                    .as_deref()
                    .map(PathBuf::from)
                    .unwrap_or_else(default_index_dir);
                let articles = load_articles_file(&args.input)?;
                let mut index = rsnews::ArticleIndex::open(&dir)?;
                let count = index.add_articles(&articles)?;
                eprintln!("Indexed {count} article(s) into {}", dir.display());
                Ok(())
            }
            #[cfg(not(feature = "index"))]
            {
                let _ = args;
                Err(rsnews::Error::Unsupported(
                    "index: rebuild with `--features index` to enable the Tantivy index".into(),
                ))
            }
        }
        Command::Query(args) => {
            #[cfg(feature = "index")]
            {
                let dir = args
                    .dir
                    .as_deref()
                    .map(PathBuf::from)
                    .unwrap_or_else(default_index_dir);
                let index = rsnews::ArticleIndex::open(&dir)?;
                let options = rsnews::IndexQuery {
                    limit: args.limit,
                    source: args.source.clone(),
                    language: args.language.clone(),
                    category: args.category.clone(),
                    from_date: args.from_date.clone(),
                    to_date: args.to_date.clone(),
                };
                let results = index.search(&args.query, &options)?;
                emit_articles(&results, &args.output, &user_cfg)
            }
            #[cfg(not(feature = "index"))]
            {
                let _ = args;
                Err(rsnews::Error::Unsupported(
                    "query: rebuild with `--features index` to enable the Tantivy index".into(),
                ))
            }
        }
        Command::Serve(args) => {
            #[cfg(feature = "serve")]
            {
                rsnews::serve::serve(Arc::clone(&client), &args.host, args.port)
            }
            #[cfg(not(feature = "serve"))]
            {
                let _ = args;
                Err(rsnews::Error::Unsupported(
                    "serve: rebuild with `--features serve` to enable the HTTP service".into(),
                ))
            }
        }
        Command::Tui(args) => {
            #[cfg(feature = "tui")]
            {
                let config = FetchConfig {
                    category: args.category.clone().unwrap_or_else(|| "general".into()),
                    sort_by: args
                        .sort
                        .clone()
                        .or_else(|| cfg_str(&user_cfg, "sort_by").map(str::to_string))
                        .unwrap_or_else(|| "date".into()),
                    discovery: DiscoveryConfig {
                        language: args
                            .language
                            .clone()
                            .or_else(|| cfg_str(&user_cfg, "language").map(str::to_string)),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                rsnews::ui::run_tui(Arc::clone(&client), &config, args.input.as_deref())?;
                Ok(())
            }
            #[cfg(not(feature = "tui"))]
            {
                let _ = (args.category, args.language, args.sort, args.input);
                Err(rsnews::Error::Unsupported(
                    "tui: rebuild with `--features tui` to enable the terminal UI".into(),
                ))
            }
        }
        Command::Completions(args) => {
            let shell = match args.shell.as_str() {
                "bash" => Shell::Bash,
                "zsh" => Shell::Zsh,
                "fish" => Shell::Fish,
                "powershell" => Shell::PowerShell,
                "elvish" => Shell::Elvish,
                other => {
                    return Err(rsnews::Error::config(format!(
                        "completions: unsupported shell {other:?}"
                    )));
                }
            };
            let mut cmd = Cli::command();
            generate(shell, &mut cmd, "rsnews", &mut std::io::stdout());
            Ok(())
        }
        Command::Man => {
            let man = Man::new(Cli::command());
            let mut buf = Vec::new();
            man.render(&mut buf)?;
            print!("{}", String::from_utf8_lossy(&buf));
            Ok(())
        }
    }
}

fn cli_cache() -> Option<Arc<RedbCache>> {
    if std::env::var_os("RSNEWS_NO_CACHE").is_some() {
        return None;
    }
    RedbCache::new(default_cache_path()).ok().map(Arc::new)
}

#[cfg(feature = "index")]
fn default_index_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RSNEWS_INDEX_DIR") {
        return PathBuf::from(dir);
    }
    default_cache_path().with_file_name("index")
}

#[cfg(feature = "index")]
fn load_articles_file(path: &str) -> Result<Vec<Article>> {
    let text = std::fs::read_to_string(path)?;
    let payload: Value = serde_json::from_str(&text)
        .map_err(|e| rsnews::Error::config(format!("invalid JSON in {path}: {e}")))?;
    let (articles, clusters) = parse_export_payload(&payload);
    let mut out = articles.unwrap_or_default();
    if let Some(clusters) = clusters {
        for cluster in clusters {
            out.push(cluster.representative.clone());
            out.extend(cluster.articles);
        }
    }
    Ok(out)
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

fn parse_export_payload(payload: &Value) -> (Option<Vec<Article>>, Option<Vec<Cluster>>) {
    let items: Vec<Value> = if let Some(obj) = payload.as_object() {
        if let Some(clusters) = obj.get("clusters").and_then(Value::as_array) {
            let clusters: Vec<Cluster> =
                clusters.iter().filter_map(Cluster::from_value).collect();
            return (None, Some(clusters));
        }
        obj.get("articles").and_then(Value::as_array).cloned().unwrap_or_default()
    } else {
        payload.as_array().cloned().unwrap_or_default()
    };
    let is_cluster = items.first().is_some_and(|item| {
        item.get("articles").is_some_and(Value::is_array)
            && item.get("size").is_some_and(Value::is_number)
    });
    if is_cluster {
        (None, Some(items.iter().filter_map(Cluster::from_value).collect()))
    } else {
        (Some(items.iter().map(Article::from_json).collect()), None)
    }
}

fn main() -> ExitCode {
    init_tracing();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

//! Public orchestration API — mirrors `api.py` in the Python package.
//!
//! Sync-only (Python's `async_` variants have no counterpart; the sync
//! core is what the CLI/MCP/UI consumers need). All functions take a
//! `Client<T: Transport>` so tests run entirely on `MockTransport`;
//! production callers use `http::default_client()`.
//!
//! Fetch fallback chain and env escape hatches live in
//! `feeds::duckduckgo::fetch_raw`; search is Google News RSS based,
//! mirroring Python.

use std::collections::HashSet;

use crate::rsnews::config::{FetchConfig, SearchConfig};
use crate::rsnews::error::Result;
use crate::rsnews::feeds::{self, duckduckgo, SearchOptions};
use crate::rsnews::http::{Client, Transport};
use crate::rsnews::model::Article;
use crate::rsnews::process::batch::{self, BatchOptions, BatchResult};
use crate::rsnews::process::pipeline::{self, PipelineOptions};
use crate::rsnews::util::text::normalize_title;
use crate::rsnews::util::url::normalize as normalize_url;

pub use crate::rsnews::process::cluster::{cluster_articles, Cluster, ClusterOptions};
pub use crate::rsnews::process::dedupe::dedupe_articles;
pub use crate::rsnews::process::rank::rank_articles;
pub use crate::rsnews::process::token_filter::filter_articles;

fn fetch_pipeline_options(config: &FetchConfig) -> PipelineOptions {
    PipelineOptions {
        max_results: config.discovery.max_results,
        language: config.discovery.language.clone(),
        whitelist: config.discovery.whitelist.clone(),
        blacklist: config.discovery.blacklist.clone(),
        sort_by: config.sort_by.clone(),
        full_content: config.discovery.full_content,
        search_in: Some(config.discovery.search_in.clone()),
        ..Default::default()
    }
}

fn search_pipeline_options(config: &SearchConfig) -> PipelineOptions {
    PipelineOptions {
        max_results: config.discovery.max_results,
        language: config.discovery.language.clone(),
        query: Some(config.query.clone()),
        query_mode: config.query_mode.clone(),
        exclude_terms: config.exclude_terms.clone(),
        whitelist: config.discovery.whitelist.clone(),
        blacklist: config.discovery.blacklist.clone(),
        sort_by: config.sort_by.clone(),
        full_content: config.discovery.full_content,
        search_in: Some(config.discovery.search_in.clone()),
        ..Default::default()
    }
}


/// Online-decode Google URLs on final pipeline stories (representatives
/// and their similar articles) in parallel. Raw stages resolve only
/// embedded tokens; this pays network decodes for survivors only.
fn decode_stories<T: Transport + Sync>(client: &Client<T>, stories: &mut [Article]) {
    let mut links: Vec<String> = Vec::new();
    for story in stories.iter() {
        links.push(story.url.clone());
        links.extend(story.similar_articles.iter().map(|a| a.url.clone()));
    }
    let resolved = feeds::resolve_links_parallel(client, &links);
    if resolved.is_empty() {
        return;
    }
    for story in stories.iter_mut() {
        if let Some(url) = resolved.get(&story.url) {
            story.url = url.clone();
        }
        for related in &mut story.similar_articles {
            if let Some(url) = resolved.get(&related.url) {
                related.url = url.clone();
            }
        }
    }
}

/// Live category/location news via the multi-tier fallback chain.
pub fn fetch<T: Transport + Sync>(client: &Client<T>, config: &FetchConfig) -> Result<Vec<Article>> {
    let config = config.clone().validate()?;
    let raw = duckduckgo::fetch_raw(client, &config);
    let mut stories = pipeline::run_pipeline(client, raw, &fetch_pipeline_options(&config));
    decode_stories(client, &mut stories);
    Ok(stories)
}

/// Keyword search via Google News RSS.
pub fn search<T: Transport + Sync>(
    client: &Client<T>,
    config: &SearchConfig,
    country: Option<&str>,
) -> Result<Vec<Article>> {
    let config = config.clone().validate()?;
    let exclude_refs: Vec<&str> = config
        .exclude_terms
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|s| s.as_str())
        .collect();
    let options = SearchOptions::new(config.query.clone())
        .mode(config.query_mode.clone())
        .exclude(&exclude_refs)
        .date_range(config.start_date.as_deref(), config.end_date.as_deref())
        .time_limit(config.discovery.time_limit.clone());
    let raw = feeds::search_raw(
        client,
        &options,
        country,
        config.discovery.language.as_deref(),
        config.discovery.max_results,
    );
    let mut stories = pipeline::run_pipeline(client, raw, &search_pipeline_options(&config));
    decode_stories(client, &mut stories);
    Ok(stories)
}

/// Fetch full article content, metadata, images, videos. Never errors:
/// failures degrade to an empty article (see `fetch::article`).
pub fn get_article<T: Transport>(client: &Client<T>, url: &str, timeout_secs: u64) -> Article {
    crate::rsnews::fetch::article::get_article(client, url, timeout_secs)
}

/// Search a single news domain, scoped via Google News + `site:`.
pub fn search_site<T: Transport + Sync>(
    client: &Client<T>,
    keyword: &str,
    domain: &str,
    limit: usize,
    query_mode: &str,
    language: Option<&str>,
    full_content: bool,
) -> Vec<Article> {
    let raw = feeds::search_site(client, keyword, domain, limit * 2);
    let mut stories = pipeline::run_pipeline(
        client,
        raw,
        &PipelineOptions {
            max_results: limit,
            language: language.map(str::to_string),
            query: Some(keyword.to_string()),
            query_mode: query_mode.to_string(),
            full_content,
            ..Default::default()
        },
    );
    decode_stories(client, &mut stories);
    stories
}

#[derive(Clone, Debug)]
pub struct DiscoverOptions {
    pub max_pages: Option<usize>,
    pub max_depth: Option<usize>,
    pub prefer_rss: bool,
    pub full_content: bool,
}

impl Default for DiscoverOptions {
    fn default() -> Self {
        DiscoverOptions { max_pages: None, max_depth: None, prefer_rss: true, full_content: false }
    }
}

/// Discover and fetch articles from any news-provider URL: RSS discovery
/// first (when `prefer_rss`), otherwise same-domain crawl.
pub fn discover_and_get<T: Transport + Sync>(
    client: &Client<T>,
    website_url: &str,
    limit: usize,
    options: &DiscoverOptions,
) -> Vec<Article> {
    if options.prefer_rss {
        if let Some(rss_url) = feeds::discover_rss_feed(client, website_url, 10) {
            let articles = feeds::from_rss(client, &rss_url, limit * 3, true);
            if !articles.is_empty() {
                let mut stories = pipeline::run_pipeline(
                    client,
                    articles,
                    &PipelineOptions {
                        max_results: limit,
                        full_content: options.full_content,
                        ..Default::default()
                    },
                );
                decode_stories(client, &mut stories);
                return stories;
            }
        }
    }
    let crawl_options = crate::rsnews::fetch::CrawlOptions {
        max_pages: options.max_pages,
        max_depth: options.max_depth,
        ..Default::default()
    };
    // Sitemap seeds (newest first) when available; else crawl the start URL.
    let budget = options.max_pages.unwrap_or(40);
    let seeds: Vec<String> = crate::rsnews::fetch::crawler::discover_sitemap_entries(client, website_url, budget)
        .into_iter()
        .map(|entry| entry.url)
        .collect();
    let articles = if seeds.is_empty() {
        crate::rsnews::fetch::crawl_site(client, website_url, &crawl_options)
    } else {
        crate::rsnews::fetch::crawler::crawl_many_with_stats(client, &seeds, &crawl_options).0
    };
    let mut stories = pipeline::run_pipeline(
        client,
        articles,
        &PipelineOptions { max_results: limit, ..Default::default() },
    );
    decode_stories(client, &mut stories);
    stories
}

/// Keyword search via the keyless GDELT Doc API (ArtList mode),
/// through the same pipeline as Google News search.
pub fn search_gdelt<T: Transport + Sync>(
    client: &Client<T>,
    config: &SearchConfig,
    options: &feeds::gdelt::GdeltOptions,
) -> Result<Vec<Article>> {
    let config = config.clone().validate()?;
    let raw = feeds::gdelt::search_raw(
        client,
        &config.query,
        config.discovery.max_results,
        options,
    );
    Ok(pipeline::run_pipeline(client, raw, &search_pipeline_options(&config)))
}

/// Fetch articles from every feed in an OPML subscription list
/// (`per_feed_limit` items each), then run the standard pipeline.
pub fn articles_from_opml<T: Transport>(
    client: &Client<T>,
    opml_xml: &str,
    per_feed_limit: usize,
    max_results: usize,
) -> Vec<Article> {
    let mut raw: Vec<Article> = Vec::new();
    for feed in feeds::opml::parse_opml(opml_xml) {
        raw.extend(feeds::from_rss(client, &feed.url, per_feed_limit, true));
    }
    pipeline::run_pipeline(
        client,
        raw,
        &PipelineOptions { max_results, ..Default::default() },
    )
}

pub fn batch_summarize<T: Transport + Sync>(
    client: &Client<T>,
    urls: &[String],
    options: &BatchOptions,
) -> Vec<BatchResult> {
    batch::batch_summarize(client, urls, options)
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchSummary {
    pub article: Article,
    pub result: BatchResult,
}

pub fn search_and_summarize<T: Transport + Sync>(
    client: &Client<T>,
    query: &str,
    limit: usize,
    options: &BatchOptions,
) -> Result<Vec<SearchSummary>> {
    let mut config = SearchConfig::new(query);
    config.discovery.max_results = limit;
    let articles = search(client, &config, None)?;
    if articles.is_empty() {
        return Ok(Vec::new());
    }
    let urls: Vec<String> = articles.iter().map(|a| a.url.clone()).filter(|u| !u.is_empty()).collect();
    let results = batch::batch_summarize(client, &urls, options);
    let by_url: std::collections::HashMap<String, &BatchResult> =
        results.iter().map(|r| (r.url.clone(), r)).collect();
    let mut out = Vec::new();
    for article in articles {
        if let Some(result) = by_url.get(&article.url) {
            out.push(SearchSummary { article, result: (*result).clone() });
        }
    }
    Ok(out)
}

fn only_unseen(
    stories: Vec<Article>,
    seen_urls: &mut HashSet<String>,
    seen_titles: &mut HashSet<String>,
) -> Vec<Article> {
    let mut fresh = Vec::new();
    for story in stories {
        let mut members = vec![story.clone()];
        members.extend(story.similar_articles.iter().cloned());
        let urls: HashSet<String> = members
            .iter()
            .map(|a| a.url.clone())
            .filter(|u| !u.is_empty())
            .map(|u| normalize_url(&u))
            .collect();
        let title_key = normalize_title(&story.title);
        if !urls.is_empty() && urls.iter().all(|u| seen_urls.contains(u)) {
            continue;
        }
        if urls.is_empty() && (title_key.is_empty() || seen_titles.contains(&title_key)) {
            continue;
        }
        seen_urls.extend(urls);
        if !title_key.is_empty() {
            seen_titles.insert(title_key);
        }
        fresh.push(story);
    }
    fresh
}

/// Polling search stream: yields only newly-seen stories per cycle.
pub struct SearchStream<'a, T: Transport + Sync> {
    client: &'a Client<T>,
    config: SearchConfig,
    country: Option<String>,
    seen_urls: HashSet<String>,
    seen_titles: HashSet<String>,
}

impl<'a, T: Transport + Sync> SearchStream<'a, T> {
    pub fn new(client: &'a Client<T>, config: SearchConfig, country: Option<&str>) -> Result<Self> {
        Ok(SearchStream {
            client,
            config: config.validate()?,
            country: country.map(str::to_string),
            seen_urls: HashSet::new(),
            seen_titles: HashSet::new(),
        })
    }
}

impl<T: Transport + Sync> Iterator for SearchStream<'_, T> {
    type Item = Vec<Article>;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let processed = search(self.client, &self.config, self.country.as_deref())
                .unwrap_or_default();
            let fresh = only_unseen(processed, &mut self.seen_urls, &mut self.seen_titles);
            if !fresh.is_empty() {
                return Some(fresh);
            }
            let wait = self.config.refresh_interval.unwrap_or(60);
            std::thread::sleep(std::time::Duration::from_secs(wait));
        }
    }
}

pub fn stream_search<'a, T: Transport + Sync>(
    client: &'a Client<T>,
    config: SearchConfig,
    country: Option<&str>,
) -> Result<SearchStream<'a, T>> {
    SearchStream::new(client, config, country)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::http::mock::MockTransport;
    use crate::rsnews::http::RetryPolicy;

    fn client(mock: MockTransport) -> Client<MockTransport> {
        Client::new(mock).with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 })
    }

    #[test]
    fn fetch_via_google_tier_end_to_end() {
        // Google News category feed through the full pipeline.
        let feed_url = crate::rsnews::feeds::fetch_feed_url("tech", None);
        let mock = MockTransport::new();
        mock.on_get(
            &feed_url,
            200,
            r#"<rss><channel><title>Tech</title>
            <item><title>Quantum chips advance - Wire</title><link>https://wire.example/q</link>
            <pubDate>Sat, 01 Aug 2026 10:00:00 GMT</pubDate><description>Quantum summary</description></item>
            </channel></rss>"#,
        );
        let config = FetchConfig { category: "tech".into(), ..Default::default() };
        let out = fetch(&client(mock), &config).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source, "Wire");
    }

    #[test]
    fn search_end_to_end() {
        let opts = SearchOptions::new("climate talks");
        let feed_url = crate::rsnews::feeds::search_feed_url(&opts, None, None);
        let mock = MockTransport::new();
        mock.on_get(
            &feed_url,
            200,
            r#"<rss><channel><title>Google News</title>
            <item><title>Climate talks resume - Daily</title><link>https://daily.example/c</link>
            <description>Climate talks summary</description><source>Daily</source></item>
            </channel></rss>"#,
        );
        let config = SearchConfig::new("climate talks");
        let out = search(&client(mock), &config, None).unwrap();
        assert_eq!(out.len(), 1);
        // Google entries keep the full feed title; source comes from <source>.
        assert_eq!(out[0].title, "Climate talks resume - Daily");
        assert_eq!(out[0].source, "Daily");
    }
}

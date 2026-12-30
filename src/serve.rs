//! Local HTTP/JSON service (`serve` feature) over the synchronous `api`.
//!
//! Uses `tiny_http` (pure Rust, blocking) so the library core stays
//! synchronous. Each connection is handled on its own scoped thread, which
//! lets long-lived SSE streams (`GET /stream`) coexist with JSON requests.
//!
//! Endpoints:
//!
//! | Method | Path | Purpose |
//! |---|---|---|
//! | GET | `/` | Service info + endpoint list |
//! | GET | `/health` | Liveness + crate version |
//! | GET/POST | `/fetch` | Category/location news (`api::fetch`) |
//! | GET/POST | `/search` | Keyword news search (`api::search`) |
//! | GET/POST | `/extract` | Fetch + extract one URL (`api::get_article`) |
//! | GET/POST | `/source` | Additional sources: hackernews, bluesky, arxiv, pubmed |
//! | GET/POST | `/discover` | Site discovery (`api::discover_and_get`) |
//! | GET | `/stream` | Server-Sent Events stream of new search results |
//!
//! Query parameters mirror the CLI flags (`q`, `limit`, `language`, `sort`,
//! `mode`, `country`, `category`, `location`, `url`, `name`, `whitelist`,
//! `blacklist`, `full_content`, `start_date`, `end_date`, `time_limit`,
//! `interval`, ...). POST endpoints accept the same keys as a JSON object
//! body. Errors are JSON `{"error": "..."}` with a 4xx/5xx status.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::sync::Arc;

use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, Server, StatusCode};

use crate::api;
use crate::config::{DiscoveryConfig, FetchConfig, SearchConfig};
use crate::http::{Client, Transport};
use crate::model::Article;
use crate::util::text::normalize_title;
use crate::util::url::normalize as normalize_url;

const JSON_CT: &str = "application/json; charset=utf-8";

/// A fully materialized JSON response.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

/// Result of routing one request: either a JSON reply or an SSE search
/// stream to be wired up by the server loop.
pub enum Endpoint {
    Json(Reply),
    Stream {
        config: SearchConfig,
        country: Option<String>,
    },
}

fn json_reply(status: u16, value: &Value) -> Reply {
    Reply {
        status,
        content_type: JSON_CT,
        body: serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into()),
    }
}

fn error_reply(status: u16, message: impl Into<String>) -> Reply {
    json_reply(status, &json!({ "error": message.into() }))
}

fn articles_reply(articles: &[Article]) -> Reply {
    let value = Value::Array(articles.iter().map(Article::to_json).collect());
    json_reply(200, &value)
}

fn split_target(target: &str) -> (&str, HashMap<String, String>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut params = HashMap::new();
    for (key, value) in crate::util::url::parse_query(query) {
        params.insert(key, value);
    }
    (path, params)
}

fn merge_body(params: &mut HashMap<String, String>, body: &str) -> std::result::Result<(), Reply> {
    if body.trim().is_empty() {
        return Ok(());
    }
    let value: Value = serde_json::from_str(body)
        .map_err(|e| error_reply(400, format!("invalid JSON body: {e}")))?;
    let Some(object) = value.as_object() else {
        return Err(error_reply(400, "request body must be a JSON object"));
    };
    for (key, value) in object {
        let text = match value {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Null => continue,
            other => other.to_string(),
        };
        params.insert(key.clone(), text);
    }
    Ok(())
}

fn param<'a>(params: &'a HashMap<String, String>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| params.get(*key))
        .map(String::as_str)
        .filter(|value| !value.is_empty())
}

fn parse_usize(
    params: &HashMap<String, String>,
    key: &str,
    default: usize,
) -> std::result::Result<usize, Reply> {
    match params.get(key) {
        None => Ok(default),
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| error_reply(400, format!("`{key}` must be a non-negative integer"))),
    }
}

fn parse_u64(
    params: &HashMap<String, String>,
    key: &str,
    default: u64,
) -> std::result::Result<u64, Reply> {
    match params.get(key) {
        None => Ok(default),
        Some(raw) => raw
            .parse::<u64>()
            .map_err(|_| error_reply(400, format!("`{key}` must be a non-negative integer"))),
    }
}

fn parse_bool(params: &HashMap<String, String>, key: &str, default: bool) -> bool {
    match params.get(key).map(|v| v.to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

fn csv_param(params: &HashMap<String, String>, key: &str) -> Option<Vec<String>> {
    params.get(key).map(|raw| {
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    })
}

fn discovery_from(params: &HashMap<String, String>) -> std::result::Result<DiscoveryConfig, Reply> {
    let limit = parse_usize(params, "limit", 20)?;
    Ok(DiscoveryConfig {
        max_results: limit,
        time_limit: param(params, &["time_limit", "time-limit"]).unwrap_or("d").to_string(),
        language: param(params, &["language", "lang"]).map(str::to_string),
        whitelist: csv_param(params, "whitelist"),
        blacklist: csv_param(params, "blacklist"),
        full_content: parse_bool(params, "full_content", false),
        ..Default::default()
    })
}

fn search_config_from(params: &HashMap<String, String>) -> std::result::Result<SearchConfig, Reply> {
    let Some(query) = param(params, &["q", "query"]) else {
        return Err(error_reply(400, "missing required query parameter `q`"));
    };
    let discovery = discovery_from(params)?;
    Ok(SearchConfig {
        discovery,
        query: query.to_string(),
        query_mode: param(params, &["mode", "query_mode"]).unwrap_or("any").to_string(),
        exclude_terms: csv_param(params, "exclude"),
        sort_by: param(params, &["sort", "sort_by"]).unwrap_or("date").to_string(),
        start_date: param(params, &["start_date", "from"]).map(str::to_string),
        end_date: param(params, &["end_date", "to"]).map(str::to_string),
        refresh_interval: None,
    })
}

fn elapsed_reply(err: impl std::fmt::Display) -> Reply {
    error_reply(400, err.to_string())
}

fn route_json<T: Transport + Sync>(
    client: &Client<T>,
    path: &str,
    params: &HashMap<String, String>,
) -> Reply {
    match path {
        "/" => json_reply(
            200,
            &json!({
                "name": "rsnews",
                "version": env!("CARGO_PKG_VERSION"),
                "endpoints": [
                    "/health", "/fetch", "/search", "/extract", "/source",
                    "/discover", "/stream"
                ],
            }),
        ),
        "/health" => json_reply(
            200,
            &json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") }),
        ),
        "/fetch" => {
            let discovery = match discovery_from(params) {
                Ok(d) => d,
                Err(reply) => return reply,
            };
            let config = FetchConfig {
                discovery,
                category: param(params, &["category", "cat"])
                    .unwrap_or("general")
                    .to_string(),
                location: param(params, &["location", "region"]).map(str::to_string),
                sort_by: param(params, &["sort", "sort_by"]).unwrap_or("date").to_string(),
                refresh_interval: None,
            };
            match api::fetch(client, &config) {
                Ok(articles) => articles_reply(&articles),
                Err(err) => elapsed_reply(err),
            }
        }
        "/search" => {
            let config = match search_config_from(params) {
                Ok(c) => c,
                Err(reply) => return reply,
            };
            let country = param(params, &["country", "cc"]);
            match api::search(client, &config, country) {
                Ok(articles) => articles_reply(&articles),
                Err(err) => elapsed_reply(err),
            }
        }
        "/extract" => {
            let Some(url) = param(params, &["url", "u"]) else {
                return error_reply(400, "missing required query parameter `url`");
            };
            let timeout = match parse_u64(params, "timeout", 15) {
                Ok(t) => t,
                Err(reply) => return reply,
            };
            let article = api::get_article(client, url, timeout);
            json_reply(200, &article.to_json())
        }
        "/source" => {
            let Some(source) = param(params, &["name", "source"]) else {
                return error_reply(400, "missing required query parameter `name`");
            };
            let Some(query) = param(params, &["q", "query"]) else {
                return error_reply(400, "missing required query parameter `q`");
            };
            let limit = match parse_usize(params, "limit", 10) {
                Ok(l) => l,
                Err(reply) => return reply,
            };
            match api::search_source(client, source, query, limit) {
                Ok(articles) => articles_reply(&articles),
                Err(err) => elapsed_reply(err),
            }
        }
        "/discover" => {
            let Some(url) = param(params, &["url", "u"]) else {
                return error_reply(400, "missing required query parameter `url`");
            };
            let limit = match parse_usize(params, "limit", 10) {
                Ok(l) => l,
                Err(reply) => return reply,
            };
            let max_pages = match params.get("max_pages") {
                None => None,
                Some(raw) => match raw.parse::<usize>() {
                    Ok(v) => Some(v),
                    Err(_) => return error_reply(400, "`max_pages` must be a non-negative integer"),
                },
            };
            let max_depth = match params.get("max_depth") {
                None => None,
                Some(raw) => match raw.parse::<usize>() {
                    Ok(v) => Some(v),
                    Err(_) => return error_reply(400, "`max_depth` must be a non-negative integer"),
                },
            };
            let options = api::DiscoverOptions {
                max_pages,
                max_depth,
                prefer_rss: parse_bool(params, "rss", true),
                full_content: parse_bool(params, "full_content", false),
            };
            let articles = api::discover_and_get(client, url, limit, &options);
            articles_reply(&articles)
        }
        _ => error_reply(404, format!("unknown endpoint `{path}`")),
    }
}

/// Route a request without performing any network I/O for unknown paths.
/// Returns either a JSON reply or the parameters for an SSE stream.
pub fn route<T: Transport + Sync>(
    client: &Client<T>,
    method: &str,
    target: &str,
    body: &str,
) -> Endpoint {
    let method = method.to_ascii_uppercase();
    let (path, mut params) = split_target(target);
    if method == "POST" {
        if let Err(reply) = merge_body(&mut params, body) {
            return Endpoint::Json(reply);
        }
    }
    let readable = method == "GET" || method == "HEAD" || method == "POST";
    if !readable {
        return Endpoint::Json(error_reply(
            405,
            format!("method `{method}` is not allowed"),
        ));
    }
    if method == "POST"
        && !matches!(
            path,
            "/fetch" | "/search" | "/extract" | "/source" | "/discover"
        )
    {
        return Endpoint::Json(error_reply(
            405,
            format!("POST is not supported for `{path}`"),
        ));
    }
    if path == "/stream" {
        if method != "GET" {
            return Endpoint::Json(error_reply(405, "`/stream` requires GET"));
        }
        let mut config = match search_config_from(&params) {
            Ok(c) => c,
            Err(reply) => return Endpoint::Json(reply),
        };
        if params.contains_key("interval") {
            let interval = match parse_u64(&params, "interval", 60) {
                Ok(v) => v,
                Err(reply) => return Endpoint::Json(reply),
            };
            config.refresh_interval = Some(interval);
        }
        if let Err(err) = config.clone().validate() {
            return Endpoint::Json(error_reply(400, err.to_string()));
        }
        return Endpoint::Stream {
            config,
            country: param(&params, &["country", "cc"]).map(str::to_string),
        };
    }
    Endpoint::Json(route_json(client, path, &params))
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

/// SSE reader that polls `api::search` and emits only newly-seen articles.
struct SseReader<T: Transport + Sync + 'static> {
    client: Arc<Client<T>>,
    config: SearchConfig,
    country: Option<String>,
    interval: u64,
    seen_urls: HashSet<String>,
    seen_titles: HashSet<String>,
    buffer: Vec<u8>,
    offset: usize,
    sent_hello: bool,
}

impl<T: Transport + Sync + 'static> SseReader<T> {
    fn new(client: Arc<Client<T>>, config: SearchConfig, country: Option<String>) -> Self {
        let interval = config.refresh_interval.unwrap_or(60);
        SseReader {
            client,
            config,
            country,
            interval,
            seen_urls: HashSet::new(),
            seen_titles: HashSet::new(),
            buffer: Vec::new(),
            offset: 0,
            sent_hello: false,
        }
    }
}

impl<T: Transport + Sync + 'static> Read for SseReader<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.offset >= self.buffer.len() {
            if !self.sent_hello {
                self.sent_hello = true;
                self.buffer = b": connected\n\n".to_vec();
            } else {
                loop {
                    let processed = api::search(
                        &self.client,
                        &self.config,
                        self.country.as_deref(),
                    )
                    .unwrap_or_default();
                    let fresh = only_unseen(
                        processed,
                        &mut self.seen_urls,
                        &mut self.seen_titles,
                    );
                    if !fresh.is_empty() {
                        let value =
                            Value::Array(fresh.iter().map(Article::to_json).collect());
                        let payload =
                            serde_json::to_string(&value).unwrap_or_else(|_| "[]".into());
                        self.buffer =
                            format!("event: articles\ndata: {payload}\n\n").into_bytes();
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(self.interval));
                }
            }
            self.offset = 0;
        }
        let remaining = &self.buffer[self.offset..];
        let n = remaining.len().min(buf.len());
        buf[..n].copy_from_slice(&remaining[..n]);
        self.offset += n;
        Ok(n)
    }
}

fn header(line: &str) -> Header {
    line.parse::<Header>()
        .unwrap_or_else(|_| "Content-Type: text/plain".parse().unwrap())
}

fn respond_reply(request: Request, reply: Reply) {
    let response = Response::from_string(reply.body)
        .with_status_code(StatusCode(reply.status))
        .with_header(header(&format!("Content-Type: {}", reply.content_type)));
    let _ = request.respond(response);
}

fn handle_http<T: Transport + Sync + 'static>(
    client: Arc<Client<T>>,
    mut request: Request,
) {
    let method = request.method().as_str().to_string();
    let target = request.url().to_string();
    let mut body = String::new();
    if method.eq_ignore_ascii_case("POST") {
        let _ = request.as_reader().read_to_string(&mut body);
    }
    match route(&client, &method, &target, &body) {
        Endpoint::Json(reply) => respond_reply(request, reply),
        Endpoint::Stream { config, country } => {
            let headers = vec![
                header("Content-Type: text/event-stream"),
                header("Cache-Control: no-cache"),
            ];
            let response = Response::new(
                StatusCode(200),
                headers,
                SseReader::new(client, config, country),
                None,
                None,
            );
            let _ = request.respond(response);
        }
    }
}

/// Start the blocking HTTP server. Returns only if binding fails; normal
/// operation runs until the process is interrupted.
pub fn serve<T: Transport + Sync + 'static>(
    client: Arc<Client<T>>,
    host: &str,
    port: u16,
) -> crate::Result<()> {
    let addr = format!("{host}:{port}");
    let server = Server::http(&addr)
        .map_err(|e| crate::error::Error::config(format!("serve: cannot bind {addr}: {e}")))?;
    let server = Arc::new(server);
    eprintln!(
        "rsnews serve listening on http://{addr} (version {})",
        env!("CARGO_PKG_VERSION")
    );
    for request in server.incoming_requests() {
        let client = Arc::clone(&client);
        std::thread::spawn(move || handle_http(client, request));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeds::{SearchOptions, search_feed_url};
    use crate::http::RetryPolicy;
    use crate::http::mock::MockTransport;

    fn mock_client(mock: MockTransport) -> Client<MockTransport> {
        Client::new(mock).with_retry(RetryPolicy {
            max_attempts: 1,
            base_delay_ms: 0,
            max_delay_ms: 0,
        })
    }

    #[test]
    fn health_and_unknown_routes() {
        let client = mock_client(MockTransport::new());
        let Endpoint::Json(health) = route(&client, "GET", "/health", "") else {
            panic!("expected json");
        };
        assert_eq!(health.status, 200);
        let body: Value = serde_json::from_str(&health.body).unwrap();
        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));

        let Endpoint::Json(missing) = route(&client, "GET", "/nope", "") else {
            panic!("expected json");
        };
        assert_eq!(missing.status, 404);
    }

    #[test]
    fn missing_and_invalid_parameters_are_400() {
        let client = mock_client(MockTransport::new());
        let Endpoint::Json(reply) = route(&client, "GET", "/search", "") else {
            panic!("expected json");
        };
        assert_eq!(reply.status, 400);
        assert!(reply.body.contains("`q`"));

        let Endpoint::Json(reply) = route(&client, "GET", "/search?q=ai&limit=abc", "") else {
            panic!("expected json");
        };
        assert_eq!(reply.status, 400);
        assert!(reply.body.contains("limit"));
    }

    #[test]
    fn search_route_returns_articles_from_feed() {
        let feed_url = search_feed_url(&SearchOptions::new("climate talks"), None, None);
        let mock = MockTransport::new();
        mock.on_get(
            &feed_url,
            200,
            r#"<rss><channel><title>Google News</title>
            <item><title>Climate talks resume - Daily</title><link>https://daily.example/c</link>
            <description>Climate talks summary</description><source>Daily</source></item>
            </channel></rss>"#,
        );
        let client = mock_client(mock);
        let Endpoint::Json(reply) = route(
            &client,
            "GET",
            "/search?q=climate%20talks&limit=5&country=us",
            "",
        ) else {
            panic!("expected json");
        };
        assert_eq!(reply.status, 200, "body: {}", reply.body);
        let body: Value = serde_json::from_str(&reply.body).unwrap();
        assert_eq!(body.as_array().unwrap().len(), 1);
        assert_eq!(body[0]["title"], "Climate talks resume - Daily");
    }

    #[test]
    fn post_search_accepts_json_body_and_stream_is_routed() {
        let feed_url = search_feed_url(&SearchOptions::new("budget"), None, None);
        let mock = MockTransport::new();
        mock.on_get(
            &feed_url,
            200,
            r#"<rss><channel><title>Google News</title>
            <item><title>Budget passes - Wire</title><link>https://wire.example/b</link>
            <description>Budget summary</description><source>Wire</source></item>
            </channel></rss>"#,
        );
        let client = mock_client(mock);
        let Endpoint::Json(reply) =
            route(&client, "POST", "/search", r#"{"q":"budget","limit":3}"#)
        else {
            panic!("expected json");
        };
        assert_eq!(reply.status, 200, "body: {}", reply.body);

        let Endpoint::Stream { config, .. } =
            route(&client, "GET", "/stream?q=ai&interval=5", "")
        else {
            panic!("expected stream");
        };
        assert_eq!(config.query, "ai");
        assert_eq!(config.refresh_interval, Some(5));

        let Endpoint::Json(reply) =
            route(&client, "GET", "/stream?q=ai&interval=1", "")
        else {
            panic!("expected json error");
        };
        assert_eq!(reply.status, 400);
    }
}

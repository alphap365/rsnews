//! HTTP boundary.
//!
//! Everything network-facing goes through the `Transport` trait, so the
//! whole app is testable with the in-memory `MockTransport` and swappable to
//! a future native TLS backend without touching callers.

pub mod mock;
pub mod ureq;

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::cache::FeedCache;
use crate::error::{Error, Result};

const HTTP_CACHE_NS: &str = "http";
const DEFAULT_HTTP_CACHE_TTL_SECS: u64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    Get,
    Post,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout_secs: u64,
    pub follow_redirects: bool,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Self {
        Request {
            method: Method::Get,
            url: url.into(),
            headers: Vec::new(),
            body: None,
            timeout_secs: 20,
            follow_redirects: true,
        }
    }

    pub fn post(url: impl Into<String>, body: Vec<u8>) -> Self {
        Request {
            method: Method::Post,
            url: url.into(),
            headers: Vec::new(),
            body: Some(body),
            timeout_secs: 20,
            follow_redirects: true,
        }
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }

    pub fn no_redirects(mut self) -> Self {
        self.follow_redirects = false;
        self
    }
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// Body decoded to text: honors the `charset=` in Content-Type via
    /// `encoding_rs` (ISO-8859-1, Shift_JIS, GBK, UTF-16, …), falling
    /// back to UTF-8 lossy when no/unknown charset is declared.
    pub fn text(&self) -> String {
        if let Some(charset) = self.header("content-type").and_then(charset_from_content_type) {
            if let Some(encoding) = encoding_rs::Encoding::for_label(charset.as_bytes()) {
                let (decoded, _, _) = encoding.decode(&self.body);
                return decoded.into_owned();
            }
        }
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let lower = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == lower)
            .map(|(_, v)| v.as_str())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Turn a non-2xx response into an error.
    pub fn error_for_status(self) -> Result<Response> {
        if self.is_success() {
            Ok(self)
        } else {
            Err(Error::Http { status: self.status, url: self.url })
        }
    }
}

fn charset_from_content_type(content_type: &str) -> Option<String> {
    for part in content_type.split(';') {
        let part = part.trim();
        if let Some(value) = part.to_ascii_lowercase().strip_prefix("charset=") {
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

pub trait Transport: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response>;
}

fn encode_cached_response(response: &Response) -> Value {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    json!({
        "status": response.status,
        "url": response.url,
        "headers": response
            .headers
            .iter()
            .map(|(k, v)| json!([k, v]))
            .collect::<Vec<_>>(),
        "body": STANDARD.encode(&response.body),
    })
}

fn decode_cached_response(value: &Value) -> Option<Response> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let status = u16::try_from(value.get("status")?.as_u64()?).ok()?;
    let url = value.get("url")?.as_str()?.to_string();
    let headers = value
        .get("headers")?
        .as_array()?
        .iter()
        .filter_map(|pair| {
            let pair = pair.as_array()?;
            Some((pair.first()?.as_str()?.to_string(), pair.get(1)?.as_str()?.to_string()))
        })
        .collect();
    let body = STANDARD.decode(value.get("body")?.as_str()?).ok()?;
    Some(Response { status, url, headers, body })
}

/// Retry/backoff policy for idempotent retries on transport errors and
/// rate-limit / 5xx responses.
#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy { max_attempts: 3, base_delay_ms: 100, max_delay_ms: 2_000 }
    }
}

/// A transport wrapper with a default user agent, headers, retries, and an
/// optional conditional-GET (ETag / Last-Modified) response cache.
pub struct Client<T: Transport> {
    transport: T,
    user_agent: String,
    retry: RetryPolicy,
    cache: Option<Arc<dyn FeedCache>>,
    cache_ttl: Option<u64>,
}

impl<T: Transport> Client<T> {
    pub fn new(transport: T) -> Self {
        Client {
            transport,
            user_agent: crate::util::user_agents::DEFAULT_USER_AGENT.to_string(),
            retry: RetryPolicy::default(),
            cache: None,
            cache_ttl: Some(DEFAULT_HTTP_CACHE_TTL_SECS),
        }
    }

    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Enable conditional GET caching (ETag / Last-Modified / 304) backed by
    /// any `FeedCache` (for example a shared `RedbCache`).
    pub fn with_cache(mut self, cache: Arc<dyn FeedCache>) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Override the HTTP cache TTL (default 24 hours).
    pub fn with_cache_ttl(mut self, ttl_secs: Option<u64>) -> Self {
        self.cache_ttl = ttl_secs;
        self
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Read a value from the attached cache (`None` when no cache is set).
    /// Used by the feeds layer to cache Google URL decode results.
    pub fn cache_get(&self, namespace: &str, key: &str) -> Option<Value> {
        self.cache.as_ref()?.get(namespace, key)
    }

    /// Store a value in the attached cache with this client's TTL.
    pub fn cache_store(&self, namespace: &str, key: &str, value: Value) {
        if let Some(cache) = self.cache.as_ref() {
            cache.set(namespace, key, value, self.cache_ttl);
        }
    }

    fn prepare(&self, mut request: Request) -> Request {
        if !request
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        {
            request.headers.push(("User-Agent".into(), self.user_agent.clone()));
        }
        if !request
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("accept-encoding"))
        {
            request.headers.push(("Accept-Encoding".into(), "identity".into()));
        }
        request
    }

    fn cacheable(request: &Request) -> bool {
        if request.method != Method::Get {
            return false;
        }
        !request.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("cache-control")
                && (v.to_ascii_lowercase().contains("no-cache")
                    || v.to_ascii_lowercase().contains("no-store"))
        })
    }

    fn cached_response(&self, url: &str) -> Option<Response> {
        let cache = self.cache.as_ref()?;
        let value = cache.get(HTTP_CACHE_NS, url)?;
        decode_cached_response(&value)
    }

    fn store_response(&self, url: &str, response: &Response) {
        let Some(cache) = self.cache.as_ref() else { return };
        if response.status != 200 {
            return;
        }
        cache.set(
            HTTP_CACHE_NS,
            url,
            encode_cached_response(response),
            self.cache_ttl,
        );
        tracing::debug!(url, "http response stored in cache");
    }

    /// Send with retries on retryable failures. When a cache is configured,
    /// GET responses carry `If-None-Match` / `If-Modified-Since` validators
    /// and a `304 Not Modified` reply is served from the cached body.
    pub fn send(&self, request: Request) -> Result<Response> {
        let mut request = self.prepare(request);
        let mut cached: Option<Response> = None;
        if Self::cacheable(&request) {
            cached = self.cached_response(&request.url);
            if let Some(entry) = &cached {
                tracing::debug!(
                    method = ?request.method,
                    url = %request.url,
                    "http cache hit; sending conditional validators"
                );
                if !request
                    .headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("if-none-match"))
                {
                    if let Some(etag) = entry.header("etag") {
                        request.headers.push(("If-None-Match".into(), etag.to_string()));
                    }
                }
                if !request
                    .headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("if-modified-since"))
                {
                    if let Some(lm) = entry.header("last-modified") {
                        request
                            .headers
                            .push(("If-Modified-Since".into(), lm.to_string()));
                    }
                }
            }
        }

        let mut attempt = 0u32;
        let outcome = loop {
            attempt += 1;
            let outcome = self.transport.send(&request);
            if let (Ok(resp), Some(entry)) = (&outcome, &cached) {
                if resp.status == 304 {
                    tracing::debug!(url = %request.url, "http 304 not modified; serving cached body");
                    if let Some(cache) = self.cache.as_ref() {
                        // Refresh TTL on validation so cache entries stay warm.
                        cache.set(
                            HTTP_CACHE_NS,
                            &request.url,
                            encode_cached_response(entry),
                            self.cache_ttl,
                        );
                    }
                    return Ok(entry.clone());
                }
            }
            let retryable = match &outcome {
                Ok(resp) => {
                    !resp.is_success()
                        && matches!(resp.status, 408 | 425 | 429 | 500..=599)
                }
                Err(err) => err.is_retryable(),
            };
            if !retryable || attempt >= self.retry.max_attempts {
                break outcome;
            }
            let delay = self
                .retry
                .base_delay_ms
                .saturating_mul(1u64 << (attempt - 1).min(16))
                .min(self.retry.max_delay_ms);
            tracing::debug!(
                url = %request.url,
                attempt,
                delay_ms = delay,
                "http request retry"
            );
            if delay > 0 {
                thread::sleep(Duration::from_millis(delay));
            }
        };

        if let Ok(resp) = &outcome {
            if Self::cacheable(&request) && resp.status == 200 {
                self.store_response(&request.url, resp);
            }
        }
        outcome
    }

    pub fn get(&self, url: &str) -> Result<Response> {
        self.send(Request::get(url))
    }

    pub fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<Response> {
        let encoded = form
            .iter()
            .map(|(k, v)| format!("{}={}", crate::util::url::quote_plus(k), crate::util::url::quote_plus(v)))
            .collect::<Vec<_>>()
            .join("&");
        self.send(
            Request::post(url, encoded.into_bytes())
                .header("Content-Type", "application/x-www-form-urlencoded"),
        )
    }
}

/// Production client: ureq over rustls (see `ureq` module).
pub type DefaultClient = Client<ureq::UreqTransport>;

/// Build the production client with default UA and retry policy.
pub fn default_client() -> DefaultClient {
    Client::new(ureq::UreqTransport::new())
}

/// Build the production client with conditional GET caching enabled.
pub fn default_client_with_cache(cache: Arc<dyn FeedCache>) -> DefaultClient {
    default_client().with_cache(cache)
}

#[cfg(test)]
mod tests {
    use super::mock::MockTransport;
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct FlakyTransport {
        failures: AtomicU32,
    }

    impl Transport for FlakyTransport {
        fn send(&self, _request: &Request) -> Result<Response> {
            let remaining = self.failures.load(Ordering::SeqCst);
            if remaining > 0 {
                self.failures.fetch_sub(1, Ordering::SeqCst);
                return Err(Error::transport("simulated failure"));
            }
            Ok(Response {
                status: 200,
                url: "https://x".into(),
                headers: Vec::new(),
                body: b"ok".to_vec(),
            })
        }
    }

    #[test]
    fn adds_default_headers() {
        let mock = MockTransport::new();
        mock.on_get("https://example.com/", 200, "ok");
        let client = Client::new(mock).with_user_agent("TestUA/1.0");
        let resp = client.get("https://example.com/").unwrap();
        assert_eq!(resp.status, 200);
        let seen = client.transport().requests();
        assert!(seen[0].headers.iter().any(|(k, v)| k == "User-Agent" && v == "TestUA/1.0"));
    }

    #[test]
    fn retries_transport_failures_then_succeeds() {
        let client = Client::new(FlakyTransport { failures: AtomicU32::new(2) }).with_retry(RetryPolicy {
            max_attempts: 3,
            base_delay_ms: 0,
            max_delay_ms: 0,
        });
        let resp = client.get("https://x").unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(client.transport().failures.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn gives_up_after_max_attempts() {
        let client = Client::new(FlakyTransport { failures: AtomicU32::new(5) }).with_retry(RetryPolicy {
            max_attempts: 2,
            base_delay_ms: 0,
            max_delay_ms: 0,
        });
        let err = client.get("https://x").unwrap_err();
        assert!(err.is_retryable());
        assert_eq!(client.transport().failures.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn does_not_retry_404() {
        let mock = MockTransport::new();
        mock.on_get("https://x/404", 404, "nope");
        let client = Client::new(mock).with_retry(RetryPolicy {
            max_attempts: 4,
            base_delay_ms: 0,
            max_delay_ms: 0,
        });
        let resp = client.get("https://x/404").unwrap();
        assert_eq!(resp.status, 404);
        assert_eq!(client.transport().requests().len(), 1);
    }

    #[test]
    fn post_form_encodes_body() {
        let mock = MockTransport::new();
        mock.on_post("https://x/form", 200, "done");
        let client = Client::new(mock);
        let resp = client.post_form("https://x/form", &[("a", "1 2"), ("b", "x&y")]).unwrap();
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(client.transport().requests()[0].body.clone().unwrap()).unwrap();
        assert_eq!(body, "a=1+2&b=x%26y");
    }

    #[test]
    fn conditional_get_cache_reuses_body_on_304() {
        let cache = std::sync::Arc::new(crate::cache::InMemoryCache::new());
        let mock = MockTransport::new();
        mock.on_get_with_headers(
            "https://example.com/feed.xml",
            200,
            "first body",
            vec![("ETag".into(), "\"v1\"".into())],
        );
        let client = Client::new(mock.clone())
            .with_cache(cache)
            .with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 });
        let first = client.get("https://example.com/feed.xml").unwrap();
        assert_eq!(first.text(), "first body");
        assert_eq!(mock.request_count(), 1);
        assert!(!mock.requests()[0]
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("if-none-match")));

        mock.on_get("https://example.com/feed.xml", 304, "");
        let second = client.get("https://example.com/feed.xml").unwrap();
        assert_eq!(second.status, 200);
        assert_eq!(second.text(), "first body");
        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[1]
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("if-none-match") && v == "\"v1\""));
    }

    #[test]
    fn post_requests_bypass_http_cache() {
        let cache = std::sync::Arc::new(crate::cache::InMemoryCache::new());
        let mock = MockTransport::new();
        mock.on_post("https://example.com/form", 200, "ok");
        let client = Client::new(mock.clone())
            .with_cache(cache)
            .with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 });
        client.post_form("https://example.com/form", &[("a", "1")]).unwrap();
        client.post_form("https://example.com/form", &[("a", "2")]).unwrap();
        assert_eq!(mock.request_count(), 2);
    }

    #[test]
    fn text_decodes_declared_charset() {
        let resp = Response {
            status: 200,
            url: "https://x".into(),
            headers: vec![("Content-Type".into(), "text/html; charset=ISO-8859-1".into())],
            body: b"caf\xe9".to_vec(), // café in Latin-1
        };
        assert_eq!(resp.text(), "café");
        let utf8 = Response { headers: vec![], body: "héllo".as_bytes().to_vec(), ..resp.clone() };
        assert_eq!(utf8.text(), "héllo");
    }
}

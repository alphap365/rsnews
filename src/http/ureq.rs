//! Transport backed by `ureq` over rustls (`ring` crypto provider).
//!
//! Replaces the old curl-subprocess backend: in-process, connection
//! pooling, gzip decoding, and no temp files. Contract preserved:
//! non-2xx responses are returned as `Response` (the `Client` retry layer
//! and feed code inspect `status`); transport failures are `Error`.
//!
//! The pooled default agent (20s global timeout, up to 10 redirects) is
//! reused for ordinary requests. Requests asking for a different timeout
//! or `follow_redirects == false` get a purpose-built agent — rare paths
//! (Google News token fetch, RSS discovery) — so pooling is only lost
//! there.

use std::sync::Once;
use std::time::Duration;

use ureq::config::Config;
use ureq::http::header::{HeaderName, HeaderValue};
use ureq::{Agent, ResponseExt as _};

use crate::rsnews::error::{Error, Result};

use super::{Method, Request, Response, Transport};

const DEFAULT_TIMEOUT_SECS: u64 = 20;
const MAX_REDIRECTS: u32 = 10;

// ring provider has no post-quantum key exchange; acceptable for the
// public news endpoints we talk to (servers negotiate classic groups).
#[allow(deprecated)]
fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn build_agent(timeout_secs: u64, follow_redirects: bool) -> Agent {
    install_crypto_provider();
    Agent::new_with_config(
        Config::builder()
            .timeout_global(Some(Duration::from_secs(timeout_secs.max(1))))
            .http_status_as_error(false)
            .max_redirects(if follow_redirects { MAX_REDIRECTS } else { 0 })
            .max_redirects_will_error(false)
            .build(),
    )
}

fn map_error(error: ureq::Error) -> Error {
    match error {
        ureq::Error::Timeout(timeout) => Error::Transport(format!("timeout: {timeout}")),
        ureq::Error::BadUri(uri) => Error::Config(format!("invalid URI: {uri}")),
        other => Error::Transport(other.to_string()),
    }
}

#[derive(Clone)]
pub struct UreqTransport {
    agent: Agent,
    timeout_secs: u64,
    /// Agents built for non-default (timeout, follow_redirects) requests,
    /// cached so parallel decode/enrichment reuses connections+TLC sessions
    /// instead of a fresh Agent (and handshake) per request.
    agent_cache: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(u64, bool), Agent>>>,
}

impl UreqTransport {
    pub fn new() -> Self {
        UreqTransport {
            agent: build_agent(DEFAULT_TIMEOUT_SECS, true),
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            agent_cache: Default::default(),
        }
    }

    pub fn with_timeout_secs(timeout_secs: u64) -> Self {
        UreqTransport {
            agent: build_agent(timeout_secs, true),
            timeout_secs,
            agent_cache: Default::default(),
        }
    }

    fn agent_for(&self, request: &Request) -> Agent {
        if request.timeout_secs == self.timeout_secs && request.follow_redirects {
            return self.agent.clone();
        }
        let key = (request.timeout_secs, request.follow_redirects);
        if let Ok(cache) = self.agent_cache.lock() {
            if let Some(agent) = cache.get(&key) {
                return agent.clone();
            }
        }
        let agent = build_agent(request.timeout_secs, request.follow_redirects);
        if let Ok(mut cache) = self.agent_cache.lock() {
            cache.entry(key).or_insert_with(|| agent.clone());
            return cache.get(&key).cloned().unwrap_or(agent);
        }
        agent
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        UreqTransport::new()
    }
}

impl Transport for UreqTransport {
    fn send(&self, request: &Request) -> Result<Response> {
        // Validate/normalize with the WHATWG parser first: rejects garbage
        // as Config errors and guarantees a URI ureq accepts.
        let parsed = crate::rsnews::util::url::parse(&request.url)
            .ok_or_else(|| Error::Config(format!("invalid URL: {}", request.url)))?;
        let uri = parsed.to_string();
        for (name, value) in &request.headers {
            HeaderName::from_bytes(name.as_bytes())
                .map_err(|e| Error::Config(format!("invalid header name {name:?}: {e}")))?;
            HeaderValue::from_str(value)
                .map_err(|e| Error::Config(format!("invalid value for header {name:?}: {e}")))?;
        }

        let agent = self.agent_for(request);
        let mut response = match request.method {
            Method::Get => {
                let mut builder = agent.get(&uri);
                for (name, value) in &request.headers {
                    builder = builder.header(name.as_str(), value.as_str());
                }
                builder.call().map_err(map_error)?
            }
            Method::Post => {
                let mut builder = agent.post(&uri);
                for (name, value) in &request.headers {
                    builder = builder.header(name.as_str(), value.as_str());
                }
                let body = request.body.as_deref().unwrap_or(&[]);
                builder.send(body).map_err(map_error)?
            }
        };

        let status = response.status().as_u16();
        let url = response.get_uri().to_string();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_str().unwrap_or("").to_string()))
            .collect();
        let body = response.body_mut().read_to_vec().map_err(map_error)?;
        Ok(Response { status, url, headers, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_url_is_config_error_not_panic() {
        let transport = UreqTransport::new();
        let err = transport.send(&Request::get("not a url")).unwrap_err();
        assert!(matches!(err, Error::Config(_)), "got {err:?}");
        let err = transport.send(&Request::get("")).unwrap_err();
        assert!(matches!(err, Error::Config(_)), "got {err:?}");
    }

    #[test]
    fn header_injection_is_rejected() {
        let transport = UreqTransport::new();
        let request = Request::get("https://example.com")
            .header("X-Good", "ok")
            .header("X-Bad", "a\r\nInjected: 1");
        let err = transport.send(&request).unwrap_err();
        assert!(matches!(err, Error::Config(_)), "got {err:?}");
    }

    /// Live smoke test: opt-in so `cargo test` stays offline.
    #[test]
    #[ignore = "hits the network"]
    fn live_get() {
        let transport = UreqTransport::new();
        let resp = transport
            .send(&Request::get("https://news.google.com/rss?hl=en-US&gl=US&ceid=US:en"))
            .unwrap();
        assert_eq!(resp.status, 200);
        assert!(resp.text().contains("<rss"));
    }
}

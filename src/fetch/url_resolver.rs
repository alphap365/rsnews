//! URL resolution and classification — mirrors `fetch/url_resolver.py`.
//!
//! Google News redirect decoding lives in `feeds::google_news` (it needs
//! a `Transport` for the exchange tier); everything else delegates to the
//! `util::url` domain helpers.

use crate::rsnews::http::{Client, Transport};
use crate::rsnews::util::url;

pub fn is_google_news_url(url: &str) -> bool {
    url::is_google_news(url)
}

/// Decode a Google News redirect to its destination; unchanged otherwise.
pub fn resolve_url<T: Transport>(client: &Client<T>, url: &str) -> String {
    if !is_google_news_url(url) {
        return url.to_string();
    }
    crate::rsnews::feeds::google_news::resolve_url(client, url)
}

/// Resolve Google News redirects if present.
pub fn clean_url<T: Transport>(client: &Client<T>, url: &str) -> String {
    if url.is_empty() || !is_google_news_url(url) {
        url.to_string()
    } else {
        resolve_url(client, url)
    }
}

pub fn is_aggregator_source(source: &str) -> bool {
    url::is_aggregator_source(source)
}

pub fn aggregator_domain_name(url: &str) -> Option<&'static str> {
    url::aggregator_domain_name(url)
}

pub fn is_hub_url(url: &str) -> bool {
    url::is_hub(url)
}

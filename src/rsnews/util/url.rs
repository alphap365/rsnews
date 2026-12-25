//! URL parsing, joining and normalization.
//!
//! Parsing/joining/query coding delegate to the pure-Rust `url` and
//! `percent-encoding` crates (WHATWG URL). The domain logic the Python
//! package layers on top — tracking-param stripping, dedupe keys, hub and
//! aggregator detection — stays here, operating on `url::Url`.
//!
//! Contract inherited from the Python layer: anything unparseable returns
//! `None` / the input unchanged ("never raise, degrade to input").

pub use ::url::Url;

/// Query parameters that never affect article identity.
const TRACKING_PARAMS: &[&str] = &[
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "fbclid",
    "gclid",
    "igshid",
    "ref",
    "ref_src",
    "ito",
    "smid",
];

/// WordPress-style permalinks where the article id lives in the query.
const ARTICLE_QUERY_KEYS: &[&str] = &["p", "page_id", "article", "story", "newsid", "nid", "aid"];

/// Parse an absolute URL. Returns `None` when invalid.
pub fn parse(input: &str) -> Option<Url> {
    Url::parse(input.trim()).ok()
}

/// Domain helpers on top of `url::Url` (extension trait, not a wrapper type).
pub trait UrlExt {
    /// Host without a leading `www.` — display source and aggregator key.
    /// (Named `bare_domain`: `url::Url::domain()` is an inherent method
    /// returning `Option<Domain>` and would shadow a trait `domain`.)
    fn bare_domain(&self) -> String;
    /// `host[:port]`, omitting the scheme's default port.
    fn netloc(&self) -> String;
    fn is_google_news(&self) -> bool;
}

impl UrlExt for Url {
    fn bare_domain(&self) -> String {
        let host = self.host_str().unwrap_or("");
        host.strip_prefix("www.").unwrap_or(host).to_string()
    }

    fn netloc(&self) -> String {
        let host = self.host_str().unwrap_or("");
        match self.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        }
    }

    fn is_google_news(&self) -> bool {
        self.host_str().is_some_and(|h| h == "news.google.com")
    }
}

/// Resolve `reference` against `base` (RFC 3986 / WHATWG join semantics).
/// Falls back to the raw reference when it cannot be joined.
pub fn join(base: &Url, reference: &str) -> String {
    let reference = reference.trim();
    if reference.is_empty() {
        return base.to_string();
    }
    match base.join(reference) {
        Ok(joined) => joined.to_string(),
        Err(_) => reference.to_string(),
    }
}

/// Percent-decode `%XX` sequences. Invalid escapes are kept literally.
pub fn percent_decode(input: &str) -> String {
    percent_encoding::percent_decode_str(input).decode_utf8_lossy().into_owned()
}

/// Percent-decode `%XX` sequences and `+` as space (form/query semantics).
pub fn form_decode(input: &str) -> String {
    percent_decode(&input.replace('+', " "))
}

/// Percent-encode, keeping RFC 3986 unreserved characters and `safe`.
/// (Loop form because `percent-encoding` sets must be `'static` while
/// `safe` here is a runtime string; decoding uses the crate.)
pub fn percent_encode(input: &str, safe: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let c = *byte as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~') || safe.contains(c) {
            out.push(c);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// `quote_plus` semantics used by Python's `urlencode`
/// (`url::form_urlencoded` byte serialization: space → `+`).
pub fn quote_plus(input: &str) -> String {
    ::url::form_urlencoded::byte_serialize(input.as_bytes()).collect()
}

pub fn parse_query(query: &str) -> Vec<(String, String)> {
    ::url::form_urlencoded::parse(query.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

pub fn encode_query(pairs: &[(String, String)]) -> String {
    let mut out = String::new();
    {
        let mut serializer = ::url::form_urlencoded::Serializer::new(&mut out);
        for (k, v) in pairs {
            serializer.append_pair(k, v);
        }
    }
    out
}

pub fn is_tracking_param(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    TRACKING_PARAMS.contains(&lower.as_str())
}

/// Dedupe key: no scheme, no `www.`, no default port, no trailing slash,
/// no tracking params, sorted query. Mirrors `dedupe.normalize_url`.
pub fn normalize(input: &str) -> String {
    let Some(url) = parse(input) else {
        return input.to_string();
    };
    let host = url.bare_domain();
    let netloc = match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };
    let path = {
        let trimmed = url.path().trim_end_matches('/');
        if trimmed.is_empty() { "/" } else { trimmed }
    };
    let mut pairs = parse_query(url.query().unwrap_or(""));
    pairs.retain(|(k, _)| !is_tracking_param(k));
    pairs.sort();
    let query = encode_query(&pairs);
    if query.is_empty() {
        format!("{netloc}{path}")
    } else {
        format!("{netloc}{path}?{query}")
    }
}

/// Homepages and listing pages, which are never single articles.
pub fn is_hub(input: &str) -> bool {
    let Some(url) = parse(input) else {
        return false;
    };
    if url.path() == "/" || url.path().is_empty() {
        let query = url.query().unwrap_or("");
        let has_article_id = parse_query(query).iter().any(|(k, _)| ARTICLE_QUERY_KEYS.contains(&k.as_str()));
        return !has_article_id;
    }
    let domain = url.bare_domain();
    let path = url.path();
    match domain.as_str() {
        "apnews.com" => path.starts_with("/hub/") || path.starts_with("/tag/"),
        "news.google.com" => path.starts_with("/topics/") || path == "/rss" || path == "/rss/",
        "reuters.com" => path.starts_with("/topic/") || path.starts_with("/section/"),
        "news.yahoo.com" => path.starts_with("/topic/") || path == "/rss" || path == "/rss/",
        "flipboard.com" => path.starts_with("/topic/"),
        "msn.com" => path == "/en-us/news/other" || path == "/en-us/news",
        "abplive.com" | "zeenews.india.com" => path.starts_with("/live") || path.starts_with("/tv"),
        _ => false,
    }
}

pub fn is_google_news(input: &str) -> bool {
    parse(input).is_some_and(|u| u.is_google_news())
}

const AGGREGATOR_SOURCES: &[&str] = &[
    "google news",
    "ap news",
    "associated press",
    "reuters",
    "yahoo news",
    "msn",
    "msn news",
    "flipboard",
    "news break",
    "newsbreak",
    "smartnews",
];

pub fn is_aggregator_source(source: &str) -> bool {
    let lower = source.trim().to_ascii_lowercase();
    AGGREGATOR_SOURCES.contains(&lower.as_str())
}

pub fn aggregator_domain_name(input: &str) -> Option<&'static str> {
    let url = parse(input)?;
    let host = url.bare_domain();
    Some(match host.as_str() {
        "news.google.com" => "Google News",
        "apnews.com" => "AP News",
        "reuters.com" => "Reuters",
        "news.yahoo.com" => "Yahoo News",
        "msn.com" => "MSN",
        "flipboard.com" => "Flipboard",
        "newsbreak.com" => "NewsBreak",
        "smartnews.com" => "SmartNews",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(s: &str) -> Url {
        parse(s).unwrap_or_else(|| panic!("failed to parse {s}"))
    }

    #[test]
    fn parses_components() {
        let u = parsed("HTTPS://News.Example.COM:8443/a/b?x=1&y=2#frag");
        assert_eq!(u.scheme(), "https");
        assert_eq!(u.host_str(), Some("news.example.com"));
        assert_eq!(u.port(), Some(8443));
        assert_eq!(u.path(), "/a/b");
        assert_eq!(u.query(), Some("x=1&y=2"));
        assert_eq!(u.fragment(), Some("frag"));
        assert_eq!(u.to_string(), "https://news.example.com:8443/a/b?x=1&y=2#frag");
    }

    #[test]
    fn default_port_is_hidden() {
        assert_eq!(parsed("https://a.com:443/x").to_string(), "https://a.com/x");
        assert_eq!(parsed("http://a.com:80/x").to_string(), "http://a.com/x");
        assert_eq!(parsed("http://a.com:8080/x").to_string(), "http://a.com:8080/x");
    }

    #[test]
    fn userinfo_is_dropped() {
        assert_eq!(parsed("https://user:pw@a.com/x").host_str(), Some("a.com"));
    }

    #[test]
    fn ipv6_authority() {
        let u = parsed("http://[::1]:8080/x");
        assert_eq!(u.host_str(), Some("[::1]"));
        assert_eq!(u.port(), Some(8080));
        assert_eq!(u.netloc(), "[::1]:8080");
    }

    #[test]
    fn relative_joins() {
        let base = parsed("https://a.com/news/2026/08/story.html");
        assert_eq!(join(&base, "other.html"), "https://a.com/news/2026/08/other.html");
        assert_eq!(join(&base, "/root.html"), "https://a.com/root.html");
        assert_eq!(join(&base, "../up.html"), "https://a.com/news/2026/up.html");
        assert_eq!(join(&base, "//cdn.a.com/x"), "https://cdn.a.com/x");
        assert_eq!(join(&base, "?page=2"), "https://a.com/news/2026/08/story.html?page=2");
        assert_eq!(join(&base, "#top"), "https://a.com/news/2026/08/story.html#top");
        assert_eq!(join(&base, "https://b.com/z"), "https://b.com/z");
    }

    #[test]
    fn percent_coding_roundtrips() {
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
        assert_eq!(form_decode("a+b%21"), "a b!");
        assert_eq!(percent_encode("a b/c", "/"), "a%20b/c");
        assert_eq!(quote_plus("a b&c"), "a+b%26c");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn query_pairs_roundtrip() {
        let pairs = parse_query("a=1&b=hello+world&flag");
        assert_eq!(pairs[0], ("a".into(), "1".into()));
        assert_eq!(pairs[1], ("b".into(), "hello world".into()));
        assert_eq!(pairs[2], ("flag".into(), "".into()));
        assert_eq!(encode_query(&pairs), "a=1&b=hello+world&flag=");
    }

    #[test]
    fn normalize_matches_python_semantics() {
        assert_eq!(
            normalize("https://www.Example.com:443/Story/?utm_source=x&b=2&a=1#top"),
            "example.com/Story?a=1&b=2"
        );
        assert_eq!(normalize("http://a.com"), "a.com/");
        assert_eq!(normalize("https://a.com/x/?ref=twitter"), "a.com/x");
    }

    #[test]
    fn normalize_leaves_garbage_alone() {
        assert_eq!(normalize("not a url"), "not a url");
        assert_eq!(normalize(""), "");
    }

    #[test]
    fn hub_detection() {
        assert!(is_hub("https://example.com/"));
        assert!(is_hub("https://example.com"));
        assert!(!is_hub("https://example.com/?p=123"));
        assert!(is_hub("https://apnews.com/hub/politics"));
        assert!(is_hub("https://news.google.com/topics/abc"));
        assert!(!is_hub("https://apnews.com/article/xyz"));
    }

    #[test]
    fn aggregator_detection() {
        assert!(is_aggregator_source("Reuters"));
        assert!(is_aggregator_source("  google news "));
        assert!(!is_aggregator_source("The Hindu"));
        assert_eq!(aggregator_domain_name("https://www.reuters.com/x"), Some("Reuters"));
        assert_eq!(aggregator_domain_name("https://example.com/x"), None);
    }

    #[test]
    fn garbage_does_not_parse() {
        assert!(parse("not a url").is_none());
        assert!(parse("").is_none());
        assert!(parse("example.com/no-scheme").is_none());
    }
}

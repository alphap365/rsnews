//! Google News redirect decoding.
//!
//! Two tiers mirror `utils/google_news.py`:
//!   1. Offline: the article token is URL-safe base64 that sometimes embeds
//!      the destination URL in plaintext.
//!   2. Online: fetch the article page for `data-n-a-sg` / `data-n-a-ts`,
//!      then POST to the `batchexecute` RPC to exchange them for the URL.

use crate::rsnews::http::{Client, Request, Transport};
use serde_json::Value;
use crate::rsnews::util::url;
use crate::rsnews::util::user_agents;

const GOOGLE_NEWS_HOST: &str = "news.google.com";
const BATCHEXECUTE_ENDPOINT: &str =
    "https://news.google.com/_/DotsSplashUi/data/batchexecute";
const TRAILING_URL_PUNCTUATION: &str = ".,;:!?)]}";

/// Extract the article token from `/articles/<token>` or `/read/<token>`.
pub fn extract_article_token(source_url: &str) -> Option<String> {
    let parsed = url::parse(source_url)?;
    let host = parsed.host_str().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
    if host != GOOGLE_NEWS_HOST {
        return None;
    }
    let trimmed = parsed.path().trim_end_matches('/');
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.len() < 2 {
        return None;
    }
    let marker = segments[segments.len() - 2];
    if marker != "articles" && marker != "read" {
        return None;
    }
    let token = url::percent_decode(segments[segments.len() - 1]);
    if token.is_empty() { None } else { Some(token) }
}

/// True when `value` is an http(s) URL whose host is not Google News.
pub fn is_external_destination_url(value: &str) -> bool {
    match url::parse(value) {
        Some(parsed) => {
            (parsed.scheme() == "http" || parsed.scheme() == "https")
                && parsed.host_str().is_some_and(|h| !h.is_empty())
                && parsed.host_str().unwrap_or("").trim_end_matches('.').to_ascii_lowercase()
                    != GOOGLE_NEWS_HOST
        }
        None => false,
    }
}

/// Find the first external URL embedded in free-form text.
fn find_url_in_text(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 8 <= bytes.len() {
        let rest = &text[i..];
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let candidate: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && !is_forbidden_url_char(*c))
                .collect();
            let trimmed = candidate.trim_end_matches(|c| TRAILING_URL_PUNCTUATION.contains(c));
            if is_external_destination_url(trimmed) {
                return Some(trimmed.to_string());
            }
        }
        // Advance one UTF-8 char.
        let ch = rest.chars().next()?;
        i += ch.len_utf8();
    }
    None
}

fn is_forbidden_url_char(c: char) -> bool {
    c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '\\')
}

/// Decode a base64 token. Accepts both standard and URL-safe alphabets and
/// tolerates missing padding. Returns bytes, or `None` on invalid input.
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let mut cleaned: String = input
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | ' ' | '\t'))
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    while cleaned.len() % 4 != 0 {
        cleaned.push('=');
    }
    STANDARD.decode(cleaned).ok()
}

/// Tier 1: look for a plaintext destination URL inside the token.
pub fn decode_embedded_destination(token: &str) -> Option<String> {
    let raw = base64_decode(token)?;
    let decoded = String::from_utf8_lossy(&raw);
    find_url_in_text(&decoded)
}

struct DecodeParams {
    signature: String,
    timestamp: String,
}

fn fetch_decode_parameters<T: Transport>(
    client: &Client<T>,
    article_token: &str,
) -> Option<DecodeParams> {
    let encoded_token = url::percent_encode(article_token, "-_");
    // Direct final-page URL first (skips Google's 302 locale hop),
    // then the legacy paths as fallbacks. Redirects still followed.
    let urls = [
        format!("https://{GOOGLE_NEWS_HOST}/rss/articles/{encoded_token}?oc=5&hl=en-US&gl=US&ceid=US:en"),
        format!("https://{GOOGLE_NEWS_HOST}/articles/{encoded_token}"),
        format!("https://{GOOGLE_NEWS_HOST}/rss/articles/{encoded_token}"),
    ];
    for article_url in urls {
        let request = Request::get(article_url).timeout(10);
        let Ok(response) = client.send(request) else { continue };
        if response.status >= 400 {
            continue;
        }
        let html = response.text();
        if let Some(params) = scan_decode_params(&html) {
            return Some(params);
        }
    }
    None
}


/// Extract decode parameters by scanning the raw page for the
/// `data-n-a-sg` / `data-n-a-ts` attributes on their jscontroller div —
/// no DOM parse of the ~600KB interstitial page (the old path's cost).
fn scan_decode_params(html: &str) -> Option<DecodeParams> {
    let mut search_from = 0usize;
    while let Some(rel) = html[search_from..].find("data-n-a-sg=") {
        let sg_pos = search_from + rel;
        let tag_start = html[..sg_pos].rfind('<')?;
        let tag_end = html[sg_pos..].find('>').map(|i| sg_pos + i)?;
        let tag = &html[tag_start..=tag_end];
        search_from = tag_end + 1;
        if !tag.contains("jscontroller") {
            continue;
        }
        let signature = extract_attr(tag, "data-n-a-sg=")?;
        let timestamp = extract_attr(tag, "data-n-a-ts=")?;
        if !signature.is_empty() && timestamp.bytes().all(|b| b.is_ascii_digit()) && !timestamp.is_empty() {
            return Some(DecodeParams { signature, timestamp });
        }
    }
    None
}

fn extract_attr(tag: &str, prefix: &str) -> Option<String> {
    let start = tag.find(prefix)? + prefix.len();
    let rest = &tag[start..];
    let rest = rest.strip_prefix('"').or_else(|| rest.strip_prefix('\''))?;
    let end = rest.find('"').or_else(|| rest.find('\''))?;
    Some(rest[..end].to_string())
}

/// Recursively hunt for an external URL in a decoded JSON value.
fn find_destination_url(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            if let Ok(nested) = serde_json::from_str::<Value>(text) {
                if let Some(found) = find_destination_url(&nested) {
                    return Some(found);
                }
            }
            find_url_in_text(text)
        }
        Value::Array(items) => items.iter().find_map(find_destination_url),
        Value::Object(pairs) => pairs.values().find_map(find_destination_url),
        _ => None,
    }
}

/// Extract a destination URL from a batchexecute response body. The body is
/// length-prefixed/lined JSON with a `)]}'` XSSI prefix; we try parsing from
/// each `[` until one yields a JSON payload.
pub fn parse_batchexecute_destination(response_text: &str) -> Option<String> {
    let text = response_text.trim_start();
    let text = text.strip_prefix(")]}'").unwrap_or(text);
    let bytes = text.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'[' {
            continue;
        }
        let rest = &text[index..];
        // The payload may be followed by another line; trim to the matching
        // array when the whole remainder is not itself valid JSON.
        if let Ok(payload) = serde_json::from_str::<Value>(rest) {
            if let Some(found) = find_destination_url(&payload) {
                return Some(found);
            }
            continue;
        }
        if let Some(prefix) = balanced_json_prefix(rest) {
            if let Ok(payload) = serde_json::from_str::<Value>(prefix) {
                if let Some(found) = find_destination_url(&payload) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// Return the shortest prefix starting at a `[` that forms a complete JSON
/// array (balancing brackets while respecting strings and escapes).
fn balanced_json_prefix(input: &str) -> Option<&str> {
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    for (i, ch) in input.char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '[' | '{' => depth += 1,
            ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&input[..i + ch.len_utf8()]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Resolve a Google News article URL to its destination. Returns `None` if
/// the input is not a Google News article URL or decoding fails.
pub fn resolve_google_news_url<T: Transport>(
    client: &Client<T>,
    source_url: &str,
) -> Option<String> {
    let token = extract_article_token(source_url)?;
    if let Some(embedded) = decode_embedded_destination(&token) {
        return Some(embedded);
    }
    let params = fetch_decode_parameters(client, &token)?;
    let timestamp: i64 = params.timestamp.parse().ok()?;

    // The garturlreq payload, matching the Python list-of-lists verbatim.
    let n = |v: i64| Value::from(v);
    let inner = Value::from(vec![
        Value::from("X"),
        Value::from("X"),
        Value::from(vec![Value::from("X"), Value::from("X")]),
        Value::Null,
        Value::Null,
        n(1),
        n(1),
        Value::from("US:en"),
        Value::Null,
        n(1),
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        n(0),
        n(1),
    ]);
    let args = Value::from(vec![
        inner,
        Value::from("X"),
        Value::from("X"),
        n(1),
        Value::from(vec![n(1), n(1), n(1)]),
        n(1),
        n(1),
        Value::Null,
        n(0),
        n(0),
        Value::Null,
        n(0),
    ]);
    let request = Value::from(vec![
        Value::from("garturlreq"),
        args,
        Value::from(token),
        Value::from(timestamp),
        Value::from(params.signature),
    ]);
    let rpc_call = Value::from(vec![
        Value::from("Fbv4je"),
        Value::from(serde_json::to_string(&request).unwrap_or_default()),
    ]);
    // f.req=[[["Fbv4je","<request json>"]]]
    let form_payload = Value::from(vec![Value::from(vec![rpc_call])]);
    let form_body = format!(
        "f.req={}",
        url::quote_plus(&serde_json::to_string(&form_payload).unwrap_or_default())
    );

    let response = client
        .send(
            Request::post(BATCHEXECUTE_ENDPOINT, form_body.into_bytes())
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("User-Agent", user_agents::DEFAULT_USER_AGENT)
                .no_redirects()
                .timeout(10),
        )
        .ok()?;
    if response.status >= 400 {
        return None;
    }
    parse_batchexecute_destination(&response.text())
}

/// Resolve a Google News URL, returning the input unchanged when nothing can
/// be decoded. Never fails.
pub fn resolve_url<T: Transport>(client: &Client<T>, input: &str) -> String {
    if !is_google_news_link(input) {
        return input.to_string();
    }
    resolve_google_news_url(client, input).unwrap_or_else(|| input.to_string())
}

/// Offline tier only: decode a destination embedded in the article
/// token (no network). Returns the input unchanged when not embedded.
pub fn resolve_embedded(input: &str) -> String {
    if !is_google_news_link(input) {
        return input.to_string();
    }
    match extract_article_token(input).and_then(|token| decode_embedded_destination(&token)) {
        Some(destination) => destination,
        None => input.to_string(),
    }
}

pub fn is_google_news_link(input: &str) -> bool {
    match url::parse(input) {
        Some(parsed) => {
            parsed.host_str().unwrap_or("").trim_end_matches('.').eq_ignore_ascii_case(GOOGLE_NEWS_HOST)
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::http::mock::MockTransport;
    use crate::rsnews::http::RetryPolicy;

    fn client(mock: MockTransport) -> Client<MockTransport> {
        Client::new(mock).with_retry(RetryPolicy {
            max_attempts: 1,
            base_delay_ms: 0,
            max_delay_ms: 0,
        })
    }

    #[test]
    fn token_extraction() {
        assert_eq!(
            extract_article_token("https://news.google.com/articles/CBMiSGh0dHBzOi8vZXhhbXBsZS5jb20vYT9xPTE"),
            Some("CBMiSGh0dHBzOi8vZXhhbXBsZS5jb20vYT9xPTE".to_string())
        );
        assert_eq!(
            extract_article_token("https://news.google.com/rss/articles/ABC123?hl=en-IN&gl=IN"),
            Some("ABC123".to_string())
        );
        assert_eq!(
            extract_article_token("https://news.google.com/read/XYZ/"),
            Some("XYZ".to_string())
        );
        assert_eq!(extract_article_token("https://example.com/articles/ABC"), None);
        assert_eq!(extract_article_token("https://news.google.com/topics/ABC"), None);
        assert_eq!(extract_article_token("not a url"), None);
    }

    #[test]
    fn base64_handles_urlsafe_and_padding() {
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("Q29ycmVjdA").unwrap(), b"Correct");
        assert!(base64_decode("!!!bad!!!").is_none());
    }

    #[test]
    fn embedded_destination_from_base64_token() {
        // "https://example.com/news/story?x=1" wrapped with surrounding bytes.
        let payload = b"\x08\x13\x22\x00\x00https://example.com/news/story?x=1\x00\x00";
        let token = encode_base64(payload);
        assert_eq!(
            decode_embedded_destination(&token).as_deref(),
            Some("https://example.com/news/story?x=1")
        );
    }

    #[test]
    fn scan_decode_params_finds_jscontroller_tag() {
        let html = r#"<div data-n-a-sg="wrong"></div><c-wiz><div jscontroller="abc" data-n-a-ts="1798193707" data-n-a-sg="sig123"></div></c-wiz>"#;
        let params = scan_decode_params(html).unwrap();
        assert_eq!(params.signature, "sig123");
        assert_eq!(params.timestamp, "1798193707");
        assert!(scan_decode_params("<p>nothing here</p>").is_none());
    }

    #[test]
    fn resolve_online_tier_via_redirect_status_body() {
        // Google serves decode params on the followed-redirect page; a
        // params body arriving with a 3xx status must still be parsed
        // (httpx raise_for_status parity), not skipped as non-2xx.
        let mock = MockTransport::new();
        mock.on_get(
            "https://news.google.com/articles/TOKEN123",
            302,
            r#"<c-wiz><div jscontroller="x" data-n-a-sg="sig123" data-n-a-ts="1798193707"></div></c-wiz>"#,
        );
        mock.on_post(
            "https://news.google.com/_/DotsSplashUi/data/batchexecute",
            200,
            ")]}'\n[[\"Fbv4je\",\"https://pub.example/story\"]]",
        );
        let resolved = resolve_url(&client(mock), "https://news.google.com/rss/articles/TOKEN123");
        assert_eq!(resolved, "https://pub.example/story");
    }

    fn encode_base64(bytes: &[u8]) -> String {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        URL_SAFE_NO_PAD.encode(bytes)
    }

    #[test]
    fn embedded_destination_ignores_google_news_urls_and_bad_tokens() {
        let payload = b"https://news.google.com/articles/other";
        assert_eq!(decode_embedded_destination(&encode_base64(payload)), None);
        assert_eq!(decode_embedded_destination("***"), None);
    }

    #[test]
    fn parses_batchexecute_escaped_rpc_format() {
        let inner = "[\"garturlres\",\"https://destination.example/path?a=1\",\"x\"]";
        let escaped = inner.replace('"', "\\\"");
        let body = format!(
            ")]}}'\n\n123\n[[\"wrb.fr\",\"Fbv4je\",\"{}\",null,null,null,\"generic\"]]\n",
            escaped
        );
        let found = parse_batchexecute_destination(&body);
        assert_eq!(found.as_deref(), Some("https://destination.example/path?a=1"));
    }

    #[test]
    fn find_url_in_text_trims_punctuation() {
        assert_eq!(
            find_url_in_text("see https://example.com/a).").as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(find_url_in_text("no link here"), None);
    }

    #[test]
    fn resolver_uses_embedded_token_without_network() {
        let mock = MockTransport::new();
        let client = client(mock);
        let payload = b"https://real.example/story";
        let token = encode_base64(payload);
        let link = format!("https://news.google.com/articles/{token}");
        assert_eq!(
            resolve_url(&client, &link),
            "https://real.example/story"
        );
        assert_eq!(client.transport().request_count(), 0);
        assert_eq!(resolve_url(&client, "https://other.com/x"), "https://other.com/x");
    }

    #[test]
    fn deliverable_through_batchexecute_flow() {
        // Token has no embedded URL -> fall through to HTML fetch + RPC.
        let mock = MockTransport::new();
        let token = encode_base64(b"\x08\x13\x22\x00\x00\x00\x00\x00\x00\x00\x00");
        // Direct final-page URL is tried first (skips the 302 locale hop).
        let article_url =
            format!("https://news.google.com/rss/articles/{token}?oc=5&hl=en-US&gl=US&ceid=US:en");
        let page = "<html><body><c-wiz><div jscontroller=\"abc\" data-n-a-sg=\"SIG123\" data-n-a-ts=\"1700000000\">x</div></c-wiz></body></html>";
        mock.on_get(&article_url, 200, page);
        let rpc_body = ")]}'\n\n123\n[[\"wrb.fr\",\"Fbv4je\",\"[\\\"garturlres\\\",\\\"https://final.example/story\\\"]\",null,null,null,\"generic\"]]\n";
        // RPC URL is fixed, no need to know the form body in advance.
        mock.on_post(BATCHEXECUTE_ENDPOINT, 200, rpc_body);
        let client = client(mock);
        let origin = format!("https://news.google.com/articles/{token}");
        assert_eq!(resolve_url(&client, &origin), "https://final.example/story");
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 2);
        let body = String::from_utf8(requests[1].body.clone().unwrap()).unwrap();
        assert!(body.contains("f.req="));
        assert!(body.contains("SIG123"));
        assert!(body.contains("1700000000"));
    }

    #[test]
    fn failed_resolution_returns_original() {
        let mock = MockTransport::new();
        mock.on_get(
            "https://news.google.com/articles/AAAA",
            404,
            "nope",
        );
        let client = client(mock);
        let original = "https://news.google.com/articles/AAAA";
        assert_eq!(resolve_url(&client, original), original);
    }
}

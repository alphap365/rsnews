//! Aggregator-aware source resolution, mirroring `core/source_resolver.py`.

use crate::rsnews::html::Document;
use serde_json::Value;
use crate::rsnews::util::url;
use crate::rsnews::util::url::UrlExt as _;

use super::common::link_href;

pub(crate) const AGGREGATOR_DOMAINS: &[&str] = &[
    "msn.com",
    "news.yahoo.com",
    "yahoo.com",
    "news.google.com",
    "flipboard.com",
    "apple.news",
    "smartnews.com",
    "news.yandex.com",
    "newsbreak.com",
];

const PUBLISHER_META_NAMES: &[&str] = &[
    "article:publisher",
    "parsely-source",
    "analyticsattributes.arc_provider",
    "provider",
    "syndication-source",
    "original-source",
];

const JSON_LD_PROVIDER_KEYS: &[&str] = &["provider", "sourceOrganization", "copyrightHolder"];

const GENERIC_TOKENS: &[&str] = &["the", "this", "a", "an", "and", "read", "more", "here"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceInfo {
    pub source: String,
    pub is_aggregator: bool,
    pub resolved: bool,
}

pub fn domain(raw_url: &str) -> String {
    match url::parse(raw_url) {
        Some(parsed) => parsed.netloc().to_ascii_lowercase().replace("www.", ""),
        None => String::new(),
    }
}

pub fn is_aggregator_domain(raw_url: &str) -> bool {
    let dom = domain(raw_url);
    if dom.is_empty() {
        return false;
    }
    AGGREGATOR_DOMAINS
        .iter()
        .any(|a| dom == *a || dom.ends_with(&format!(".{a}")))
}

fn absolutize_href(href: &str, base: &str) -> String {
    if href.starts_with("http") {
        return href.to_string();
    }
    match url::parse(base) {
        Some(parsed) => url::join(&parsed, href),
        None => href.to_string(),
    }
}

fn domain_to_name(dom: &str) -> String {
    let first = dom.split('.').next().unwrap_or("");
    super::common::title_case(&first.replace('-', " "))
}

fn off_domain_candidate(url_or_domain: Option<&str>, own_domain: &str) -> Option<String> {
    let value = url_or_domain.filter(|v| !v.is_empty())?;
    let candidate_domain = if value.contains("://") {
        domain(value)
    } else {
        value.to_ascii_lowercase().replace("www.", "")
    };
    if candidate_domain.is_empty() || candidate_domain == own_domain {
        return None;
    }
    if is_aggregator_domain(&format!("https://{candidate_domain}")) {
        return None;
    }
    Some(candidate_domain)
}

fn whitespace_run(rest: &str) -> Option<usize> {
    let n: usize = rest
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(char::len_utf8)
        .sum();
    if n == 0 { None } else { Some(n) }
}

fn meta_content(doc: &Document, name: &str) -> Option<String> {
    for meta in doc.by_tag("meta") {
        let matches = doc.attr(meta, "name") == Some(name)
            || doc.attr(meta, "property") == Some(name);
        if !matches {
            continue;
        }
        if let Some(content) = doc.attr(meta, "content") {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
            // Python only looks at vals[0]; an empty first match yields None.
            return None;
        }
    }
    None
}

/// Matches `(?:\s+on| in| by)?\s+` after a trigger verb. Returns bytes
/// consumed including the final whitespace run, or `None` if there is no
/// whitespace at all.
fn optional_connector_and_ws(rest: &str) -> Option<usize> {
    let ws = whitespace_run(rest)?;
    // `\s+on` followed by required `\s+`.
    if let Some(after_on) = rest[ws..].strip_prefix("on") {
        if let Some(ws2) = whitespace_run(after_on) {
            return Some(ws + 2 + ws2);
        }
    }
    // ` in` / ` by` (exactly one space before the word) followed by `\s+`.
    for connector in [" in", " by"] {
        if let Some(after_conn) = rest.strip_prefix(connector) {
            if let Some(ws2) = whitespace_run(after_conn) {
                return Some(connector.len() + ws2);
            }
        }
    }
    // Optional connector not taken; the required `\s+` consumes the
    // whitespace run. Any following lowercase word will then fail the
    // name capture, matching the regex.
    Some(ws)
}

/// If `rest` starts with one of the trigger phrases, return bytes consumed
/// through the trailing whitespace.
fn match_trigger(rest: &str) -> Option<usize> {
    if let Some(after) = rest.strip_prefix("originally ") {
        for verb in ["appeared", "published", "ran"] {
            if let Some(tail) = after.strip_prefix(verb) {
                if let Some(n) = optional_connector_and_ws(tail) {
                    return Some("originally ".len() + verb.len() + n);
                }
            }
        }
    }
    if let Some(after) = rest.strip_prefix("first ") {
        for verb in ["appeared", "published"] {
            if let Some(tail) = after.strip_prefix(verb) {
                if let Some(n) = optional_connector_and_ws(tail) {
                    return Some("first ".len() + verb.len() + n);
                }
            }
        }
    }
    for subject in ["this story ", "this article ", "this post "] {
        if let Some(after) = rest.strip_prefix(subject) {
            for verb in ["appeared", "was published"] {
                if let Some(tail) = after.strip_prefix(verb) {
                    if let Some(n) = optional_connector_and_ws(tail) {
                        return Some(subject.len() + verb.len() + n);
                    }
                }
            }
        }
    }
    if let Some(after_em) = rest.strip_prefix('—') {
        // `—\s*via` / `—\s*courtesy of` followed directly by `\s+` (no
        // connector word alternative here).
        let ws: usize = after_em
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(char::len_utf8)
            .sum();
        let after_ws = &after_em[ws..];
        for phrase in ["via", "courtesy of"] {
            if let Some(tail) = after_ws.strip_prefix(phrase) {
                if let Some(n) = whitespace_run(tail) {
                    return Some('—'.len_utf8() + ws + phrase.len() + n);
                }
            }
        }
    }
    None
}

fn capture_attribution_name(rest: &str) -> Option<String> {
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_uppercase() {
        return None;
    }
    let allowed = |c: char| {
        c.is_ascii_alphanumeric() || matches!(c, '&' | '.' | ',' | '\'' | '’' | '-' | ' ')
    };
    let mut count = 0usize;
    for (idx, ch) in chars {
        if count >= 1 && matches!(ch, '.' | ',' | '\n') {
            return Some(rest[..idx].to_string());
        }
        if count >= 40 || !allowed(ch) {
            return None;
        }
        count += 1;
    }
    if (1..=40).contains(&count) {
        Some(rest.to_string())
    } else {
        None
    }
}

fn search_attribution(text: &str) -> Option<String> {
    for (idx, _) in text.char_indices() {
        let rest = &text[idx..];
        if let Some(consumed) = match_trigger(rest) {
            if let Some(raw) = capture_attribution_name(&rest[consumed..]) {
                let name = raw.trim().trim_matches(|c| matches!(c, '.' | ',' | '\'' | '’' | '-'));
                return Some(name.to_string());
            }
        }
    }
    None
}

fn char_slice(input: &str, start_char: usize, end_char: Option<usize>) -> &str {
    let mut iter = input.char_indices();
    let start_byte = if start_char == 0 {
        0
    } else {
        match iter.nth(start_char) {
            Some((idx, _)) => idx,
            None => return "",
        }
    };
    match end_char {
        None => &input[start_byte..],
        Some(end) => {
            if end <= start_char {
                return "";
            }
            let len_chars = input.chars().count();
            if end >= len_chars {
                return &input[start_byte..];
            }
            let mut byte_end = input.len();
            for (count, (idx, _)) in input.char_indices().enumerate() {
                if count == end {
                    byte_end = idx;
                    break;
                }
            }
            &input[start_byte..byte_end]
        }
    }
}

fn in_text_attribution(doc: &Document) -> Option<String> {
    let text = doc.text_content(doc.root());
    if text.is_empty() {
        return None;
    }
    let total = text.chars().count();
    let head = char_slice(&text, 0, Some(4000.min(total)));
    let found = search_attribution(head).or_else(|| {
        let start = total.saturating_sub(2000);
        let tail = char_slice(&text, start, None);
        search_attribution(tail)
    })?;
    let name = found.trim().trim_matches(|c| matches!(c, '.' | ',' | '\'' | '’' | '-'));
    if name.is_empty() || GENERIC_TOKENS.contains(&name.to_ascii_lowercase().as_str()) {
        return None;
    }
    if name.chars().count() > 40 {
        return None;
    }
    Some(name.to_string())
}

fn json_ld_candidate_name(val: &Value) -> Option<String> {
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            if k == "name" {
                if let Some(s) = v.as_str() {
                    if !s.is_empty() {
                        return Some(s.trim().to_string());
                    }
                }
            }
        }
        None
    } else {
        val.as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.trim().to_string())
    }
}

/// Resolve the best available source name for an extracted article.
pub fn resolve_source(
    doc: &Document,
    page_url: &str,
    site_name: &str,
    json_ld: Option<&Value>,
) -> SourceInfo {
    let dom = domain(page_url);
    if !is_aggregator_domain(page_url) {
        let source = if !site_name.is_empty() { site_name.to_string() } else { dom };
        return SourceInfo { source, is_aggregator: false, resolved: true };
    }
    let aggregator_label = if !site_name.is_empty() { site_name } else { &dom }
        .trim()
        .to_lowercase();

    for rel in ["canonical", "amphtml"] {
        if let Some(href) = link_href(doc, rel) {
            let absolute = absolutize_href(&href, page_url);
            if let Some(off) = off_domain_candidate(Some(&absolute), &dom) {
                return SourceInfo {
                    source: domain_to_name(&off),
                    is_aggregator: true,
                    resolved: true,
                };
            }
        }
    }

    if let Some(og) = meta_content(doc, "og:url") {
        if let Some(off) = off_domain_candidate(Some(&og), &dom) {
            return SourceInfo {
                source: domain_to_name(&off),
                is_aggregator: true,
                resolved: true,
            };
        }
    }

    let mut candidates: Vec<String> = Vec::new();
    if let Some(ld) = json_ld {
        if ld.as_object().is_some_and(|o| !o.is_empty()) {
            for key in JSON_LD_PROVIDER_KEYS {
                if let Some(val) = ld.get(key) {
                    if let Some(name) = json_ld_candidate_name(val) {
                        if !name.is_empty() {
                            candidates.push(name);
                        }
                    }
                }
            }
        }
    }
    for meta_name in PUBLISHER_META_NAMES {
        if let Some(val) = meta_content(doc, meta_name) {
            if !val.is_empty() {
                candidates.push(val);
            }
        }
    }
    for cand in candidates {
        if !cand.is_empty() && cand.to_lowercase() != aggregator_label {
            return SourceInfo { source: cand, is_aggregator: true, resolved: true };
        }
    }

    if let Some(text_cand) = in_text_attribution(doc) {
        if text_cand.to_lowercase() != aggregator_label {
            return SourceInfo { source: text_cand, is_aggregator: true, resolved: true };
        }
    }

    let source = if !site_name.is_empty() { site_name.to_string() } else { dom };
    SourceInfo { source, is_aggregator: true, resolved: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_and_aggregator_checks() {
        assert_eq!(domain("https://www.msn.com/en-us/news/x"), "msn.com");
        assert!(is_aggregator_domain("https://www.msn.com/en-us/news/x"));
        assert!(is_aggregator_domain("https://news.yahoo.com/x"));
        assert!(is_aggregator_domain("https://in.news.yahoo.com/x"));
        assert!(is_aggregator_domain("https://news.google.com/rss/articles/x"));
        assert!(!is_aggregator_domain("https://example.com/news"));
        assert!(!is_aggregator_domain("not a url"));
    }

    #[test]
    fn non_aggregator_uses_site_name_or_domain() {
        let doc = Document::parse_html("<html><body></body></html>");
        let info = resolve_source(&doc, "https://www.example.com/story", "Example News", None);
        assert_eq!(info, SourceInfo { source: "Example News".into(), is_aggregator: false, resolved: true });
        let info2 = resolve_source(&doc, "https://www.example.com/story", "", None);
        assert_eq!(info2, SourceInfo { source: "example.com".into(), is_aggregator: false, resolved: true });
    }

    #[test]
    fn aggregator_canonical_off_domain_resolves() {
        let html = r#"<html><head><link rel="canonical" href="https://www.reuters.com/world/story"></head></html>"#;
        let doc = Document::parse_html(html);
        let info = resolve_source(&doc, "https://www.msn.com/en-us/news/story", "MSN", None);
        assert_eq!(info, SourceInfo { source: "Reuters".into(), is_aggregator: true, resolved: true });
    }

    #[test]
    fn aggregator_same_domain_canonical_falls_through() {
        let html = r#"<html><head><link rel="canonical" href="https://www.msn.com/en-us/news/story"></head>
            <body><meta name="article:publisher" content="The Guardian"></body></html>"#;
        let doc = Document::parse_html(html);
        let info = resolve_source(&doc, "https://www.msn.com/en-us/news/story", "MSN", None);
        assert_eq!(info.source, "The Guardian");
        assert!(info.is_aggregator && info.resolved);
    }

    #[test]
    fn aggregator_amphtml_and_og_url() {
        let html = r#"<link rel="amphtml" href="https://amp.cnn.com/cnn/story">"#;
        let doc = Document::parse_html(html);
        let info = resolve_source(&doc, "https://news.yahoo.com/story", "", None);
        assert_eq!(info.source, "Amp");

        let html2 = r#"<meta property="og:url" content="https://www.bbc.co.uk/news/story">"#;
        let doc2 = Document::parse_html(html2);
        let info2 = resolve_source(&doc2, "https://news.yahoo.com/story", "Yahoo News", None);
        assert_eq!(info2.source, "Bbc");
    }

    #[test]
    fn aggregator_json_ld_provider_and_meta_and_attribution() {
        let doc = Document::parse_html("<html></html>");
        let ld: Value = serde_json::from_str(r#"{"provider": {"name": "Associated Press"}}"#).unwrap();
        let info = resolve_source(&doc, "https://www.msn.com/x", "MSN", Some(&ld));
        assert_eq!(info.source, "Associated Press");

        let doc2 = Document::parse_html(r#"<meta name="provider" content="MSN"><meta name="syndication-source" content="Bloomberg">"#);
        let info2 = resolve_source(&doc2, "https://www.msn.com/x", "MSN", None);
        assert_eq!(info2.source, "Bloomberg");

        let doc3 = Document::parse_html(
            "<html><body><p>This story originally appeared on Reuters.</p></body></html>",
        );
        let info3 = resolve_source(&doc3, "https://www.msn.com/x", "MSN", None);
        assert_eq!(info3.source, "Reuters");
    }

    #[test]
    fn aggregator_falls_back_flagging_unresolved() {
        let html = r#"<html><body><p>Nothing useful here.</p></body></html>"#;
        let doc = Document::parse_html(html);
        let info = resolve_source(&doc, "https://www.msn.com/x", "MSN", None);
        assert_eq!(info, SourceInfo { source: "MSN".into(), is_aggregator: true, resolved: false });
        let info2 = resolve_source(&doc, "https://www.msn.com/x", "", None);
        assert_eq!(info2.source, "msn.com");
        assert!(!info2.resolved);
    }

    #[test]
    fn attribution_phrases() {
        // The trigger phrases are lowercase in the Python regex (no
        // IGNORECASE), so "This article..." at sentence start does not
        // trigger, but embedded "originally..." / "first..." does.
        let cases: &[(&str, Option<&str>)] = &[
            ("This story originally appeared on Reuters.", Some("Reuters")),
            ("It first appeared in The Guardian.", Some("The Guardian")),
            ("This article was published by Bloomberg.", None),
            ("this article was published by Bloomberg.", Some("Bloomberg")),
            ("— via TechCrunch", Some("TechCrunch")),
            ("— courtesy of The Verge", Some("The Verge")),
            ("Nothing here at all", None),
            ("Originally appeared on the", None),
            ("originally ran  in Foo News", None),
        ];
        for (text, expected) in cases {
            let doc = Document::parse_html(&format!("<html><body><p>{text}</p></body></html>"));
            let info = resolve_source(&doc, "https://www.msn.com/x", "MSN", None);
            let got = if info.resolved { Some(info.source.as_str()) } else { None };
            assert_eq!(got, *expected, "text={text:?}");
        }
    }
}

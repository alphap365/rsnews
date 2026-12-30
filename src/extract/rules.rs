//! Declarative per-site extraction rules (JSON) applied before the generic
//! JSON-LD → OpenGraph → heuristic chain.
//!
//! A rules file is either an array of rule objects or `{"rules": [...]}`:
//!
//! ```json
//! {"rules": [{
//!   "domain": "example.com",
//!   "title": "h1.headline",
//!   "author": ".byline .name",
//!   "date": "time[datetime]",
//!   "text": "article .body p",
//!   "remove": [".ad", ".newsletter"],
//!   "image": "meta[property='og:image']",
//!   "category": ".breadcrumb a"
//! }]}
//! ```
//!
//! Supported selector subset: comma-separated groups, descendant
//! combinators (whitespace), `tag`, `.class`, `#id`, and
//! `[attr]`/`[attr=value]`/`[attr="value"]` (quotes stripped).

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::error::{Error, Result};
use crate::html::{Document, NodeId};

use super::common::{absolutize, valid_date};
use super::{extract_article, ExtractedArticle};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SiteRule {
    pub domains: Vec<String>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub date: Option<String>,
    pub text: Option<String>,
    pub description: Option<String>,
    pub image: Option<String>,
    pub canonical: Option<String>,
    pub category: Option<String>,
    pub remove: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SiteRules {
    pub rules: Vec<SiteRule>,
}

fn field_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn string_list(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .map(|v| {
            if let Some(s) = v.as_str() {
                vec![s.to_string()]
            } else if let Some(items) = v.as_array() {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            } else {
                Vec::new()
            }
        })
        .unwrap_or_default()
}

impl SiteRule {
    pub fn from_value(value: &Value) -> Option<Self> {
        let mut domains = string_list(value, "domains");
        if let Some(domain) = field_string(value, "domain") {
            if !domains.contains(&domain) {
                domains.push(domain);
            }
        }
        if domains.is_empty() {
            return None;
        }
        Some(SiteRule {
            domains: domains
                .into_iter()
                .map(|d| normalize_domain(&d))
                .filter(|d| !d.is_empty())
                .collect(),
            title: field_string(value, "title"),
            author: field_string(value, "author").or_else(|| field_string(value, "authors")),
            date: field_string(value, "date").or_else(|| field_string(value, "publish_date")),
            text: field_string(value, "text").or_else(|| field_string(value, "body")),
            description: field_string(value, "description"),
            image: field_string(value, "image").or_else(|| field_string(value, "top_image")),
            canonical: field_string(value, "canonical"),
            category: field_string(value, "category"),
            remove: string_list(value, "remove"),
        })
    }
}

impl SiteRules {
    /// Parse a rules document (array or `{"rules": [...]}`).
    pub fn from_json(input: &str) -> Result<Self> {
        let value: Value = serde_json::from_str(input)
            .map_err(|e| Error::Config(format!("invalid site rules JSON: {e}")))?;
        let items = if let Some(array) = value.as_array() {
            array.clone()
        } else if let Some(array) = value.get("rules").and_then(Value::as_array) {
            array.clone()
        } else {
            return Err(Error::Config(
                "site rules must be an array or an object with a `rules` array".into(),
            ));
        };
        let rules = items.iter().filter_map(SiteRule::from_value).collect();
        Ok(SiteRules { rules })
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::from_json(&text)
    }

    /// Find the most specific rule matching a URL host (suffix match).
    pub fn for_url(&self, url: &str) -> Option<&SiteRule> {
        let host = crate::util::url::parse(url)?.host_str()?.to_ascii_lowercase();
        self.rules
            .iter()
            .filter(|rule| {
                rule.domains
                    .iter()
                    .any(|d| host == *d || host.ends_with(&format!(".{d}")))
            })
            .max_by_key(|rule| {
                rule.domains
                    .iter()
                    .filter(|d| host == **d || host.ends_with(&format!(".{d}")))
                    .map(|d| d.len())
                    .max()
                    .unwrap_or(0)
            })
    }
}

fn normalize_domain(domain: &str) -> String {
    let lower = domain.trim().to_ascii_lowercase();
    let without_scheme = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    without_scheme
        .split('/')
        .next()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_string()
}

fn match_compound(doc: &Document, id: NodeId, compound: &str) -> bool {
    if compound.is_empty() || compound == "*" {
        return true;
    }
    let mut rest = compound;
    let mut chars = rest.char_indices();
    let mut tag_end = 0usize;
    for (i, c) in chars.by_ref() {
        if c == '.' || c == '#' || c == '[' {
            break;
        }
        tag_end = i + c.len_utf8();
    }
    if tag_end > 0 {
        let tag = &rest[..tag_end];
        if !doc
            .tag(id)
            .is_some_and(|t| t.eq_ignore_ascii_case(tag))
        {
            return false;
        }
        rest = &rest[tag_end..];
    }
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '#', '[']).unwrap_or(after.len());
            let class = &after[..end];
            if !class.is_empty()
                && !doc
                    .attr(id, "class")
                    .is_some_and(|c| c.split_whitespace().any(|x| x == class))
            {
                return false;
            }
            rest = &after[end..];
        } else if let Some(after) = rest.strip_prefix('#') {
            let end = after.find(['.', '#', '[']).unwrap_or(after.len());
            let ident = &after[..end];
            if !ident.is_empty() && doc.attr(id, "id") != Some(ident) {
                return false;
            }
            rest = &after[end..];
        } else if let Some(after) = rest.strip_prefix('[') {
            let Some(end) = after.find(']') else { return false };
            let expr = &after[..end];
            let (name, expected) = match expr.split_once('=') {
                Some((n, v)) => (n.trim(), Some(v.trim().trim_matches(['"', '\'']))),
                None => (expr.trim(), None),
            };
            let actual = doc.attr(id, name);
            let ok = match expected {
                Some(v) => actual == Some(v),
                None => actual.is_some(),
            };
            if !ok {
                return false;
            }
            rest = &after[end + 1..];
        } else {
            return false;
        }
    }
    true
}

fn element_matches(doc: &Document, id: NodeId, compound: &str) -> bool {
    doc.node(id).is_element() && match_compound(doc, id, compound)
}

fn selector_matches(doc: &Document, id: NodeId, group: &str) -> bool {
    let parts: Vec<&str> = group.split_whitespace().collect();
    if parts.is_empty() || !element_matches(doc, id, parts[parts.len() - 1]) {
        return false;
    }
    let mut current = id;
    let mut remaining = parts[..parts.len() - 1].to_vec();
    while let Some(part) = remaining.last() {
        // Walk ancestors until one matches this compound selector.
        let mut matched = None;
        let mut ancestor = doc.parent(current);
        while let Some(candidate) = ancestor {
            if element_matches(doc, candidate, part) {
                matched = Some(candidate);
                break;
            }
            ancestor = doc.parent(candidate);
        }
        let Some(candidate) = matched else { return false };
        remaining.pop();
        current = candidate;
    }
    true
}

/// Select nodes matching a simple CSS selector subset, in document order.
fn select(doc: &Document, selector: &str) -> Vec<NodeId> {
    let groups: Vec<&str> = selector
        .split(',')
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .collect();
    if groups.is_empty() {
        return Vec::new();
    }
    doc.iter()
        .filter(|&id| {
            doc.node(id).is_element()
                && groups.iter().any(|group| selector_matches(doc, id, group))
        })
        .collect()
}

fn own_value(doc: &Document, id: NodeId, attribute: Option<&str>) -> String {
    if let Some(attr) = attribute {
        return doc.attr(id, attr).unwrap_or("").trim().to_string();
    }
    doc.text_content(id).trim().to_string()
}

fn parse_field_selector(spec: &str) -> (&str, Option<&str>) {
    // Trailing `@attr` (e.g. `time@datetime` or `meta[property=og:image]@content`).
    if let Some((selector, attr)) = spec.rsplit_once('@') {
        let attr = attr.trim();
        if !attr.is_empty() && !attr.contains(']') {
            return (selector.trim(), Some(attr));
        }
    }
    (spec.trim(), None)
}

fn first_text(doc: &Document, spec: &str) -> Option<String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    // Common meta-tag shorthand: `meta[property='og:image']@content`.
    let (selector, attr) = parse_field_selector(spec);
    for id in select(doc, selector) {
        let value = own_value(doc, id, attr);
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

fn all_texts(doc: &Document, spec: &str) -> Vec<String> {
    let (selector, attr) = parse_field_selector(spec);
    let mut out = Vec::new();
    for id in select(doc, selector) {
        let value = own_value(doc, id, attr);
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

fn collect_text(
    doc: &Document,
    id: NodeId,
    excluded: &HashSet<NodeId>,
    out: &mut String,
) {
    if excluded.contains(&id) {
        return;
    }
    let node = doc.node(id);
    if node.is_text() {
        out.push_str(&node.text);
        return;
    }
    let Some(tag) = node.tag.as_deref() else { return };
    if matches!(
        tag,
        "script" | "style" | "noscript" | "template" | "svg" | "nav" | "aside" | "footer"
    ) {
        return;
    }
    let is_block = matches!(
        tag,
        "p" | "div" | "section" | "article" | "br" | "li" | "h1" | "h2" | "h3" | "h4" | "blockquote"
    );
    if is_block && !out.ends_with('\n') {
        out.push('\n');
    }
    for child in &node.children {
        collect_text(doc, *child, excluded, out);
    }
    if is_block && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn rule_text(doc: &Document, rule: &SiteRule) -> Option<String> {
    let spec = rule.text.as_deref()?;
    let excluded: HashSet<NodeId> = rule
        .remove
        .iter()
        .flat_map(|sel| select(doc, sel))
        .collect();
    let mut blocks: Vec<String> = Vec::new();
    for id in select(doc, spec) {
        let mut raw = String::new();
        collect_text(doc, id, &excluded, &mut raw);
        let lines: Vec<String> = raw
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|line| !line.is_empty())
            .collect();
        // Paragraph-level matches (`p`) are joined into one body; container
        // matches already contain all their child paragraphs.
        let joined = lines.join("\n");
        if !joined.trim().is_empty() && !blocks.contains(&joined) {
            blocks.push(joined);
        }
    }
    if blocks.is_empty() {
        None
    } else if select(doc, spec).iter().all(|id| {
        doc.tag(*id)
            .is_some_and(|t| matches!(t, "p" | "li" | "blockquote"))
    }) {
        Some(blocks.join("\n"))
    } else {
        Some(blocks.join("\n\n"))
    }
}

/// Extract an article applying matching site rules on top of the generic
/// strategy chain. Fields not covered by the rule fall back to generic
/// extraction; rule-sourced fields are tagged `site_rule` in
/// `field_sources`.
pub fn extract_with_rules(
    html: &str,
    url: Option<&str>,
    rules: &SiteRules,
) -> ExtractedArticle {
    let mut base = extract_article(html, url);
    let Some(url) = url.filter(|u| !u.is_empty()) else { return base };
    let Some(rule) = rules.for_url(url) else { return base };
    let doc = Document::parse_html(html);
    macro_rules! set {
        ($field:expr, $value:expr, $target:ident) => {{
            let value: String = $value;
            if !value.is_empty() {
                base.$target = value;
                base.field_sources.retain(|(f, _)| f != $field);
                base.field_sources
                    .push(($field.to_string(), "site_rule".to_string()));
            }
        }};
    }
    if let Some(v) = rule.title.as_deref().and_then(|s| first_text(&doc, s)) {
        set!("title", v, title);
    }
    if let Some(v) = rule.description.as_deref().and_then(|s| first_text(&doc, s)) {
        base.meta_description = v.clone();
        set!("description", v, description);
    }
    if let Some(v) = rule.category.as_deref().and_then(|s| first_text(&doc, s)) {
        set!("category", v, category);
    }
    if let Some(spec) = rule.author.as_deref() {
        let authors: Vec<String> = all_texts(&doc, spec)
            .into_iter()
            .map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|v| !v.is_empty())
            .collect();
        if !authors.is_empty() {
            base.authors = authors;
            base.field_sources.retain(|(f, _)| f != "authors");
            base.field_sources.push(("authors".into(), "site_rule".into()));
        }
    }
    if let Some(v) = rule.date.as_deref().and_then(|s| first_text(&doc, s)) {
        if let Some(dt) = valid_date(&v, crate::util::dates::now_unix()) {
            base.publish_date = Some(dt);
            base.field_sources.retain(|(f, _)| f != "publish_date");
            base.field_sources.push(("publish_date".into(), "site_rule".into()));
        }
    }
    if let Some(v) = rule.image.as_deref().and_then(|s| first_text(&doc, s)) {
        let abs = absolutize(&v, Some(url));
        if !abs.is_empty() {
            base.top_image = Some(abs.clone());
            if !base.images.contains(&abs) {
                base.images.insert(0, abs);
            }
            base.field_sources.retain(|(f, _)| f != "top_image");
            base.field_sources.push(("top_image".into(), "site_rule".into()));
        }
    }
    if let Some(v) = rule.canonical.as_deref().and_then(|s| first_text(&doc, s)) {
        let abs = absolutize(&v, Some(url));
        set!("canonical", abs, canonical);
    }
    if let Some(text) = rule_text(&doc, rule) {
        if !text.trim().is_empty() {
            base.text = text;
            base.field_sources.retain(|(f, _)| f != "text");
            base.field_sources.push(("text".into(), "site_rule".into()));
        }
    }
    base
}

/// Convenience wrapper loading rules from a JSON file.
pub fn extract_with_rules_file(
    html: &str,
    url: Option<&str>,
    rules_path: impl AsRef<Path>,
) -> Result<ExtractedArticle> {
    let rules = SiteRules::from_file(rules_path)?;
    Ok(extract_with_rules(html, url, &rules))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"<html><head>
      <title>Generic Title</title>
      <meta property="og:image" content="https://cdn.example/og.jpg">
    </head><body>
      <h1 class="headline">Custom Rule Headline</h1>
      <div class="byline"><span class="name">Jane Doe</span></div>
      <div class="breadcrumb"><a href="/tech">Tech</a></div>
      <time datetime="2026-06-01T10:00:00Z">June 1</time>
      <article class="body">
        <p>First paragraph of the rule-selected article body.</p>
        <div class="ad">Buy this product now.</div>
        <p>Second paragraph explains more details about the story.</p>
      </article>
    </body></html>"#;

    #[test]
    fn site_rule_overrides_generic_fields_and_removes_noise() {
        let rules = SiteRules::from_json(
            r#"{"rules": [{
                "domain": "example.com",
                "title": "h1.headline",
                "author": ".byline .name",
                "date": "time@datetime",
                "category": ".breadcrumb a",
                "image": "meta[property='og:image']@content",
                "text": "article.body p",
                "remove": ".ad"
            }]}"#,
        )
        .unwrap();
        let out = extract_with_rules(HTML, Some("https://www.example.com/story"), &rules);
        assert_eq!(out.title, "Custom Rule Headline");
        assert_eq!(out.authors, vec!["Jane Doe".to_string()]);
        assert_eq!(out.category, "Tech");
        assert_eq!(out.top_image.as_deref(), Some("https://cdn.example/og.jpg"));
        assert!(out.text.contains("First paragraph"));
        assert!(out.text.contains("Second paragraph"));
        assert!(!out.text.contains("Buy this product"));
        assert!(out
            .field_sources
            .iter()
            .any(|(f, s)| f == "title" && s == "site_rule"));
    }

    #[test]
    fn non_matching_domain_uses_generic_extraction() {
        let rules = SiteRules::from_json(
            r#"[{"domain": "other.com", "title": "h1.headline"}]"#,
        )
        .unwrap();
        let out = extract_with_rules(HTML, Some("https://example.com/story"), &rules);
        assert!(!out
            .field_sources
            .iter()
            .any(|(_, source)| source == "site_rule"));
    }

    #[test]
    fn rejects_invalid_rules_document() {
        assert!(SiteRules::from_json("{\"bad\": true}").is_err());
        assert!(SiteRules::from_json("not json").is_err());
    }
}

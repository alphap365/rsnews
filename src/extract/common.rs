//! Shared helpers for extraction strategies: author cleaning, image junk
//! filtering, absolutization, meta lookups, and date validation.

use std::collections::HashSet;

use crate::html::{Document, NodeId};
use crate::util::dates::{self, DateTime};

pub(crate) const ALL_FIELDS: &[&str] = &[
    "title",
    "authors",
    "publish_date",
    "category",
    "text",
    "top_image",
    "images",
    "videos",
    "description",
    "site_name",
    "keywords",
    "language",
    "canonical",
];

pub(crate) type Needed = HashSet<&'static str>;

#[cfg(test)]
pub(crate) fn all_needed() -> Needed {
    ALL_FIELDS.iter().copied().collect()
}

/// Partial result produced by one strategy.
#[derive(Clone, Debug, Default)]
pub(crate) struct Partial {
    pub title: Option<String>,
    pub authors: Option<Vec<String>>,
    pub publish_date: Option<DateTime>,
    pub category: Option<String>,
    pub text: Option<String>,
    pub top_image: Option<String>,
    pub images: Option<Vec<String>>,
    pub videos: Option<Vec<String>>,
    pub description: Option<String>,
    pub site_name: Option<String>,
    pub keywords: Option<Vec<String>>,
    pub language: Option<String>,
    pub canonical: Option<String>,
}

/// Accumulated fields across strategies.
#[derive(Clone, Debug, Default)]
pub(crate) struct Collected {
    pub title: Option<String>,
    pub authors: Option<Vec<String>>,
    pub publish_date: Option<DateTime>,
    pub category: Option<String>,
    pub text: Option<String>,
    pub top_image: Option<String>,
    pub images: Option<Vec<String>>,
    pub videos: Option<Vec<String>>,
    pub description: Option<String>,
    pub site_name: Option<String>,
    pub keywords: Option<Vec<String>>,
    pub language: Option<String>,
    pub canonical: Option<String>,
}

impl Collected {
    pub fn merge(
        &mut self,
        partial: Partial,
        needed: &mut Needed,
        sources: &mut Vec<(String, String)>,
        strategy_name: &str,
    ) {
        fn accept<T>(
            needed: &mut Needed,
            field: &'static str,
            value: Option<T>,
            slot: &mut Option<T>,
            sources: &mut Vec<(String, String)>,
            strategy_name: &str,
            nonempty: impl Fn(&T) -> bool,
        ) {
            if !needed.contains(field) {
                return;
            }
            if let Some(v) = value {
                if nonempty(&v) {
                    slot.get_or_insert(v);
                    sources.push((field.to_string(), strategy_name.to_string()));
                    needed.remove(field);
                }
            }
        }
        accept(needed, "title", partial.title, &mut self.title, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "authors", partial.authors, &mut self.authors, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "publish_date", partial.publish_date, &mut self.publish_date, sources, strategy_name, |_| true);
        accept(needed, "category", partial.category, &mut self.category, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "text", partial.text, &mut self.text, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "top_image", partial.top_image, &mut self.top_image, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "images", partial.images, &mut self.images, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "videos", partial.videos, &mut self.videos, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "description", partial.description, &mut self.description, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "site_name", partial.site_name, &mut self.site_name, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "keywords", partial.keywords, &mut self.keywords, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "language", partial.language, &mut self.language, sources, strategy_name, |v| !v.is_empty());
        accept(needed, "canonical", partial.canonical, &mut self.canonical, sources, strategy_name, |v| !v.is_empty());
    }
}

/// Python `str.title()`: uppercase after any non-cased character, lowercase
/// after a cased one.
pub(crate) fn title_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_cased = false;
    for c in input.chars() {
        if c.is_alphabetic() {
            if prev_cased {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
            } else {
                for uc in c.to_uppercase() {
                    out.push(uc);
                }
            }
            prev_cased = true;
        } else {
            out.push(c);
            prev_cased = false;
        }
    }
    out
}

/// Mirrors `strategies._valid_date`: rejects pre-1995 and dates more than two
/// days in the future.
pub(crate) fn valid_date(input: &str, now_unix: i64) -> Option<DateTime> {
    let dt = dates::parse_datetime(input)?;
    if dates::is_plausible_publish(&dt, now_unix) {
        Some(dt)
    } else {
        None
    }
}

const AUTHOR_ROLE_KEYWORDS: &[&str] = &[
    "staff writer",
    "correspondent",
    "reporter",
    "editor",
    "contributor",
    "opinion",
    "columnist",
];

fn is_role_suffix(rest: &str) -> bool {
    let lower = rest.trim_start().to_ascii_lowercase();
    for kw in AUTHOR_ROLE_KEYWORDS {
        if let Some(after) = lower.strip_prefix(kw) {
            if after.trim().is_empty() {
                return true;
            }
        }
    }
    for prefix in ["special to", "updated", "published"] {
        if lower.starts_with(prefix) {
            return true;
        }
    }
    false
}

/// Strip a trailing role/date annotation like " (Staff Writer)" or
/// ", Updated 2 hours ago".
fn strip_role_suffix(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if !matches!(ch, '(' | '|' | ',' | '-') {
            continue;
        }
        let rest: String = chars[i + 1..].iter().collect();
        if is_role_suffix(&rest) {
            let before: String = chars[..i].iter().collect();
            let trimmed = before.trim_end();
            return trimmed.to_string();
        }
    }
    name.to_string()
}

/// Mirrors `strategies._clean_author_name`. Returns `None` when the string
/// does not look like a person/outlet name.
pub(crate) fn clean_author_name(raw: &str) -> Option<String> {
    let mut name = raw.trim_start();
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].eq_ignore_ascii_case(&b'b') && bytes[1].eq_ignore_ascii_case(&b'y') {
        let after = &name[2..];
        if after.starts_with(char::is_whitespace) {
            name = after.trim_start();
        }
    }
    let name = strip_role_suffix(name);
    let name = name.trim().trim_matches(|c| matches!(c, ' ' | '-' | '|' | ','));
    let len = name.chars().count();
    if name.is_empty() || len < 3 || len > 60 {
        return None;
    }
    if name.chars().any(|c| c.is_numeric()) {
        return None;
    }
    let has_alpha = name.chars().any(|c| c.is_alphabetic());
    let all_upper = has_alpha && name.chars().filter(|c| c.is_alphabetic()).all(|c| c.is_uppercase());
    if all_upper && len > 12 {
        return None;
    }
    Some(name.to_string())
}

pub(crate) fn dedupe_strings(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        if !item.is_empty() && !out.iter().any(|existing| existing == &item) {
            out.push(item);
        }
    }
    out
}

/// Trafilatura-style duplicate removal over segments (paragraphs or
/// lines, compared whitespace-normalized, at least 50 chars so short
/// coincidental segments like "Read more" survive), keeping order.
pub(crate) fn dedupe_segments(segments: Vec<String>) -> Vec<String> {
    const MIN_DUPLICATE_LENGTH: usize = 50;
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for segment in segments {
        let key = segment.split_whitespace().collect::<Vec<_>>().join(" ");
        if key.chars().count() >= MIN_DUPLICATE_LENGTH && !seen.insert(key) {
            continue;
        }
        out.push(segment);
    }
    out
}

/// Line-based variant for already-joined text (fallback paths and
/// microdata article bodies, where paragraph boundaries survive as
/// newlines).
pub(crate) fn dedupe_paragraphs(text: &str) -> String {
    let segments: Vec<String> = text.lines().map(str::to_string).collect();
    dedupe_segments(segments).join("\n")
}

/// Mirrors `strategies._is_junk_image` (case-insensitive substring table).
pub(crate) fn is_junk_image(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("data:") {
        return true;
    }
    const SUBSTRINGS: &[&str] = &[
        "/favicon",
        "sprite",
        "1x1",
        "pixel.gif",
        "pixel.png",
        "logo-",
        "logo_",
        "logo.",
        "icon-",
        "icon_",
        "icon.",
        "avatar",
        "placeholder",
        "blank.gif",
        "blank.png",
        "spacer.gif",
        "spacer.png",
        "badge",
        "social-share",
        "social_share",
    ];
    SUBSTRINGS.iter().any(|needle| lower.contains(needle))
}

/// Mirrors `strategies._absolutize`.
pub(crate) fn absolutize(raw: &str, base: Option<&str>) -> String {
    if raw.is_empty() {
        return String::new();
    }
    if raw.starts_with("http") {
        return raw.to_string();
    }
    if let Some(base) = base {
        if let Some(parsed) = crate::util::url::parse(base) {
            return crate::util::url::join(&parsed, raw);
        }
    }
    raw.to_string()
}

/// First value (even if empty) from a meta tag matching `attr=key`; used
/// where the Python `or` chain distinguishes empty strings.
pub(crate) fn meta_first(doc: &Document, key: &str, attr: &str) -> Option<String> {
    for meta in doc.by_tag("meta") {
        if doc.attr(meta, attr) == Some(key) {
            if let Some(content) = doc.attr(meta, "content") {
                return Some(content.to_string());
            }
        }
    }
    None
}

/// First `<link rel=rel>` href, trimmed nonempty.
pub(crate) fn link_href(doc: &Document, rel: &str) -> Option<String> {
    for link in doc.by_tag("link") {
        if doc.attr(link, "rel") == Some(rel) {
            if let Some(href) = doc.attr(link, "href") {
                let trimmed = href.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

/// The root document element (first element child of the synthetic root).
pub(crate) fn document_element(doc: &Document) -> Option<NodeId> {
    doc.children(doc.root())
        .iter()
        .copied()
        .find(|&id| doc.node(id).is_element())
}

/// `lang` / `xml:lang` on the document element.
pub(crate) fn root_lang(doc: &Document) -> Option<String> {
    let root = document_element(doc)?;
    if let Some(lang) = doc.attr(root, "lang") {
        if !lang.is_empty() {
            return Some(lang.to_string());
        }
    }
    if let Some(lang) = doc.attr(root, "xml:lang") {
        if !lang.is_empty() {
            return Some(lang.to_string());
        }
    }
    None
}

/// Direct text-node children of an element concatenated (XPath `text()`).
pub(crate) fn own_text(doc: &Document, id: NodeId) -> String {
    let mut out = String::new();
    for &child in doc.children(id) {
        let node = doc.node(child);
        if node.is_text() {
            out.push_str(&node.text);
        }
    }
    out
}

/// Slice the first `n` characters of a string.
pub(crate) fn take_first_chars(input: &str, n: usize) -> String {
    input.chars().take(n).collect()
}

/// Text content with selected tags' subtrees skipped (equivalent to lxml
/// `drop_tree()` which keeps tail text as a sibling).
pub(crate) fn text_content_skipping(doc: &Document, id: NodeId, skip: &[&str]) -> String {
    let mut out = String::new();
    let mut stack = vec![id];
    while let Some(nid) = stack.pop() {
        let node = doc.node(nid);
        if let Some(tag) = &node.tag {
            if skip.contains(&tag.as_str()) {
                continue;
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        } else {
            out.push_str(&node.text);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author_cleaning_matches_rules() {
        assert_eq!(clean_author_name("By Jane Doe").as_deref(), Some("Jane Doe"));
        assert_eq!(clean_author_name("BY  John Smith").as_deref(), Some("John Smith"));
        // Python's suffix regex only consumes the opening separator, not a
        // closing paren, so "(Staff Writer)" is left intact.
        assert_eq!(
            clean_author_name("Jane Doe (Staff Writer)").as_deref(),
            Some("Jane Doe (Staff Writer)")
        );
        assert_eq!(
            clean_author_name("Jane Doe (Reporter)").as_deref(),
            Some("Jane Doe (Reporter)")
        );
        assert_eq!(
            clean_author_name("Jane Doe, Updated 2 hours ago").as_deref(),
            Some("Jane Doe")
        );
        assert_eq!(
            clean_author_name("John Smith | Correspondent").as_deref(),
            Some("John Smith")
        );
        assert_eq!(clean_author_name("Jane Doe - Reporter").as_deref(), Some("Jane Doe"));
        assert_eq!(
            clean_author_name("Jane Doe - Special to The Hindu").as_deref(),
            Some("Jane Doe")
        );
        assert_eq!(clean_author_name("Jane Doe 2024"), None);
        assert_eq!(clean_author_name("Jo"), None);
        assert_eq!(clean_author_name("REUTERS NEWS AGENCY"), None);
        assert_eq!(clean_author_name("REUTERS"), Some("REUTERS".into()));
        assert_eq!(clean_author_name(""), None);
    }

    #[test]
    fn title_case_matches_python() {
        assert_eq!(title_case("hello world"), "Hello World");
        assert_eq!(title_case("reuters"), "Reuters");
        assert_eq!(title_case("bbc"), "Bbc");
        assert_eq!(title_case("tech-news"), "Tech-News");
        assert_eq!(title_case("don't stop"), "Don'T Stop");
    }

    #[test]
    fn junk_images_detected() {
        assert!(is_junk_image("data:image/png;base64,AAAA"));
        assert!(is_junk_image("https://a.com/favicon.ico"));
        assert!(is_junk_image("https://a.com/static/1x1.gif"));
        assert!(is_junk_image("https://a.com/assets/logo-dark.png"));
        assert!(is_junk_image("https://a.com/img/pixel.png"));
        assert!(is_junk_image("https://a.com/avatar/jane.jpg"));
        assert!(is_junk_image("https://a.com/images/social-share.png"));
        assert!(!is_junk_image("https://a.com/photos/story-hero.jpg"));
        assert!(!is_junk_image("https://a.com/content/image-123.jpeg"));
    }

    #[test]
    fn absolutization() {
        assert_eq!(
            absolutize("/img/a.jpg", Some("https://example.com/news/story")),
            "https://example.com/img/a.jpg"
        );
        assert_eq!(
            absolutize("img/a.jpg", Some("https://example.com/news/story")),
            "https://example.com/news/img/a.jpg"
        );
        assert_eq!(
            absolutize("https://cdn.com/a.jpg", Some("https://example.com/x")),
            "https://cdn.com/a.jpg"
        );
        assert_eq!(absolutize("/img/a.jpg", None), "/img/a.jpg");
        assert_eq!(absolutize("", Some("https://example.com")), "");
    }
}

//! DOM heuristic strategy: newspaper-style scoring with a density fallback.
//! Mirrors `HeuristicStrategy` in `core/strategies.py`.

use std::collections::HashSet;

use crate::html::{Document, NodeId};
use crate::util::dates;
use crate::util::url;
use crate::util::url::UrlExt as _;

use super::common::{
    absolutize, clean_author_name, dedupe_strings, document_element, is_junk_image, root_lang,
    take_first_chars, text_content_skipping, title_case, valid_date, Needed, Partial,
};

const MIN_TEXT_LENGTH: usize = 200;
const MAX_LINK_DENSITY: f64 = 0.5;
const STOPWORD_BONUS: f64 = 3.0;
const NEGATIVE_LINK_DENSITY: f64 = -5.0;
const SIBLING_ACCEPT_RATIO: f64 = 0.3;
const FALLBACK_MIN_PARAGRAPHS: usize = 2;

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "that", "this", "with", "from", "have", "are", "was", "were", "be", "been",
    "being", "in", "on", "at",
];

const STRIP_TAGS: &[&str] = &[
    "script", "style", "nav", "aside", "footer", "header", "form", "button", "noscript", "meta",
    "link",
];

const FALLBACK_STRIP_TAGS: &[&str] = &["nav", "footer", "header", "aside", "script", "style", "noscript"];

const VIDEO_PROVIDERS: &[&str] = &["youtube", "youtu.be", "vimeo", "dailymotion", "twitch"];

/// Elements under the document root (matching XPath `.//...` relative to the
/// root element), in document order.
fn descendant_elements(doc: &Document) -> Vec<NodeId> {
    match document_element(doc) {
        Some(root) => doc
            .descendants(root)
            .into_iter()
            .filter(|&id| doc.node(id).is_element())
            .collect(),
        None => Vec::new(),
    }
}

fn is_word_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c as u32, 0x00C0..=0x00FF)
}

fn score(doc: &Document, id: NodeId) -> f64 {
    let text = doc.text_content(id);
    if text.is_empty() {
        return 0.0;
    }
    let lowered = text.to_lowercase();
    let mut stopword_count: usize = 0;
    let mut current = String::new();
    for ch in lowered.chars() {
        if is_word_letter(ch) {
            current.push(ch);
        } else if !current.is_empty() {
            if STOPWORDS.contains(&current.as_str()) {
                stopword_count += 1;
            }
            current.clear();
        }
    }
    if !current.is_empty() && STOPWORDS.contains(&current.as_str()) {
        stopword_count += 1;
    }

    let tag = doc.tag(id).unwrap_or("").to_lowercase();
    let tag_bonus = if tag == "article" || tag == "main" {
        10.0
    } else if tag == "section" {
        5.0
    } else if tag == "div" && doc.attr(id, "class").is_some_and(|c| c.contains("content")) {
        3.0
    } else {
        0.0
    };
    let mut value = stopword_count as f64 * STOPWORD_BONUS + tag_bonus;
    if link_density(doc, id) > MAX_LINK_DENSITY {
        value += NEGATIVE_LINK_DENSITY * 4.0;
    }
    value
}

fn link_density(doc: &Document, id: NodeId) -> f64 {
    let total = doc.text_content(id).trim().chars().count();
    if total == 0 {
        return 1.0;
    }
    let links = doc.descendants_by_tag(id, "a");
    let link_len: usize = links
        .iter()
        .map(|&a| doc.text_content(a).trim().chars().count())
        .sum();
    link_len as f64 / total as f64
}

fn get_best_node(doc: &Document) -> Option<NodeId> {
    let mut candidates: Vec<(f64, NodeId)> = Vec::new();
    for id in descendant_elements(doc) {
        let tag = doc.tag(id).unwrap_or("");
        let qualifies = match tag {
            "p" | "article" | "section" => true,
            "div" => doc.attr(id, "class").is_some_and(|c| c.contains("content")),
            _ => false,
        };
        if !qualifies {
            continue;
        }
        let s = score(doc, id);
        if s > 0.0 {
            candidates.push((s, id));
        }
    }
    if candidates.is_empty() {
        return None;
    }
    // Stable sort keeps document order for ties, matching Python's
    // `sort(reverse=True, key=...)`.
    candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let (mut best_score, mut best) = candidates[0];
    let mut parent = doc.parent(best);
    let mut hops = 0;
    while let Some(p) = parent {
        if docs_root(doc, p) {
            break;
        }
        if hops >= 4 {
            break;
        }
        let tag = doc.tag(p).unwrap_or("").to_lowercase();
        if tag == "body" || tag == "html" {
            break;
        }
        let ps = score(doc, p);
        if ps > best_score * 1.2 {
            best = p;
            best_score = ps;
        }
        parent = doc.parent(p);
        hops += 1;
    }
    Some(best)
}

fn docs_root(doc: &Document, id: NodeId) -> bool {
    id == doc.root()
}

/// Preceding sibling `<p>` (or `<p>` inside div/section siblings) above the
/// sibling acceptance threshold, in document order.
fn sibling_paragraphs(doc: &Document, top: NodeId, base_score: f64) -> Vec<NodeId> {
    let threshold = base_score * SIBLING_ACCEPT_RATIO;
    let Some(parent) = doc.parent(top) else { return Vec::new() };
    let children = doc.children(parent);
    let Some(index) = children.iter().position(|&c| c == top) else { return Vec::new() };
    let mut out = Vec::new();
    for &sib in &children[..index] {
        let Some(tag) = doc.tag(sib) else { continue };
        if tag == "p" {
            if score(doc, sib) > threshold {
                out.push(sib);
            }
        } else if tag == "div" || tag == "section" {
            for &p in doc.descendants_by_tag(sib, "p").iter() {
                if score(doc, p) > threshold {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Collect `<p>` texts from `top` (descendant-or-self) while skipping strip
/// tags, matching `_clean`.
fn cleaned_paragraph_texts(doc: &Document, top: NodeId) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![top];
    while let Some(id) = stack.pop() {
        let node = doc.node(id);
        if let Some(tag) = &node.tag {
            if STRIP_TAGS.contains(&tag.as_str()) {
                continue;
            }
            if tag == "p" {
                let text = text_content_skipping(doc, id, STRIP_TAGS);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
    }
    out
}

fn extract_text(doc: &Document) -> (String, Option<NodeId>) {
    let top_node = get_best_node(doc);
    if let Some(top) = top_node {
        let base_score = score(doc, top);
        let body = cleaned_paragraph_texts(doc, top);
        let lead: Vec<String> = sibling_paragraphs(doc, top, base_score)
            .into_iter()
            .map(|p| doc.text_content(p).trim().to_string())
            .collect();
        let mut parts: Vec<String> = Vec::new();
        for t in lead.into_iter().chain(body.into_iter()) {
            if !t.is_empty() {
                parts.push(t);
            }
        }
        // Drop repeated paragraphs before joining destroys boundaries.
        let parts = super::common::dedupe_segments(parts);
        let text = parts.join(" ");
        if text.chars().count() >= MIN_TEXT_LENGTH {
            return (text, Some(top));
        }
    }
    (fallback_text(doc), None)
}

fn fallback_text(doc: &Document) -> String {
    let Some(root) = document_element(doc) else { return String::new() };
    let texts: Vec<String> = descendant_elements(doc)
        .into_iter()
        .filter(|&id| matches!(doc.tag(id), Some("p") | Some("div")))
        .map(|id| text_content_skipping(doc, id, FALLBACK_STRIP_TAGS).trim().to_string())
        .filter(|t| t.chars().count() > 120)
        .collect();
    if texts.len() >= FALLBACK_MIN_PARAGRAPHS {
        return super::common::dedupe_segments(texts).join("\n\n");
    }
    let full = text_content_skipping(doc, root, FALLBACK_STRIP_TAGS);
    let mut chunks: Vec<String> = Vec::new();
    for line in full.lines() {
        let trimmed = line.trim();
        for phrase in trimmed.split("  ") {
            let p = phrase.trim();
            if !p.is_empty() {
                chunks.push(p.to_string());
            }
        }
    }
    chunks.join("\n")
}

fn first_text_child(doc: &Document, id: NodeId) -> Option<String> {
    for &child in doc.children(id) {
        let node = doc.node(child);
        if node.is_text() {
            return Some(node.text.clone());
        }
    }
    None
}

fn extract_title(doc: &Document) -> String {
    // `//h1/text()`: the very first direct text node under any <h1>.
    let mut first_h1_text: Option<String> = None;
    'h1: for h1 in doc.by_tag("h1") {
        for &child in doc.children(h1) {
            let node = doc.node(child);
            if node.is_text() {
                first_h1_text = Some(node.text.clone());
                break 'h1;
            }
        }
    }
    if let Some(text) = first_h1_text {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let title_el = match doc.by_tag("title").into_iter().next() {
        Some(t) => t,
        None => return String::new(),
    };
    let Some(first_node) = first_text_child(doc, title_el) else {
        return String::new();
    };
    let mut title = first_node.trim().to_string();
    for delim in [" | ", " - ", " — ", " » "] {
        if let Some(idx) = title.rfind(delim) {
            let head = &title[..idx];
            let tail = &title[idx + delim.len()..];
            if !head.is_empty()
                && tail.chars().count() <= 40
                && head.chars().count() > tail.chars().count()
            {
                title = head.trim().to_string();
            }
            break;
        }
    }
    title
}

fn split_byline(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for chunk in text.split(['·', '|', ',']) {
        let mut current: Vec<&str> = Vec::new();
        for word in chunk.split_whitespace() {
            if word.eq_ignore_ascii_case("and") || word.eq_ignore_ascii_case("et") {
                if !current.is_empty() {
                    parts.push(current.join(" "));
                    current.clear();
                }
            } else {
                current.push(word);
            }
        }
        if !current.is_empty() {
            parts.push(current.join(" "));
        }
    }
    parts
}

fn authors_from_byline(doc: &Document) -> Vec<String> {
    let mut matched: Vec<NodeId> = Vec::new();
    for id in doc.iter() {
        if !doc.node(id).is_element() {
            continue;
        }
        let class = doc.attr(id, "class").unwrap_or("");
        if class.contains("byline") || class.contains("author") {
            matched.push(id);
        }
    }
    if matched.is_empty() {
        return Vec::new();
    }
    let mut text_nodes: HashSet<NodeId> = HashSet::new();
    for &el in &matched {
        for id in doc.descendants(el) {
            if doc.node(id).is_text() {
                text_nodes.insert(id);
            }
        }
    }
    let mut ids: Vec<NodeId> = text_nodes.into_iter().collect();
    ids.sort_unstable();
    let parts: Vec<&str> = ids.iter().map(|&id| doc.node(id).text.as_str()).collect();
    let txt = parts.join(" ");
    let trimmed = txt.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let cleaned: Vec<String> = split_byline(trimmed)
        .iter()
        .filter_map(|p| clean_author_name(p))
        .collect();
    dedupe_strings(cleaned)
}

fn pubdate(doc: &Document, url: Option<&str>, now_unix: i64) -> Option<dates::DateTime> {
    for time in doc.by_tag("time") {
        if let Some(datetime) = doc.attr(time, "datetime") {
            if let Some(dt) = valid_date(datetime, now_unix) {
                return Some(dt);
            }
            break;
        }
    }
    if let Some(url) = url {
        if let Some((y, m, d)) = date_in_url(url) {
            let iso = format!("{y:04}-{m:02}-{d:02}");
            if let Some(dt) = valid_date(&iso, now_unix) {
                return Some(dt);
            }
        }
    }
    None
}

fn date_in_url(url: &str) -> Option<(i32, u32, u32)> {
    let bytes = url.as_bytes();
    let mut i = 0;
    while i + 11 <= bytes.len() {
        if bytes[i] == b'/' {
            let capture = &bytes[i + 1..i + 11];
            if capture[4] == b'/'
                && capture[7] == b'/'
                && capture[0..4].iter().all(|b| b.is_ascii_digit())
                && capture[5..7].iter().all(|b| b.is_ascii_digit())
                && capture[8..10].iter().all(|b| b.is_ascii_digit())
            {
                let y: i32 = std::str::from_utf8(&capture[0..4]).ok()?.parse().ok()?;
                let m: u32 = std::str::from_utf8(&capture[5..7]).ok()?.parse().ok()?;
                let d: u32 = std::str::from_utf8(&capture[8..10]).ok()?.parse().ok()?;
                return Some((y, m, d));
            }
        }
        i += 1;
    }
    None
}

fn category_from_url(url_str: &str) -> String {
    let Some(parsed) = url::parse(url_str) else {
        return String::new();
    };
    let path = parsed.path().trim_matches('/');
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        if !seg.chars().all(|c| c.is_ascii_digit()) && seg.chars().count() > 2 {
            return title_case(&seg.replace('-', " "));
        }
    }
    String::new()
}

fn extract_images(doc: &Document, top_node: Option<NodeId>, url: Option<&str>) -> Vec<String> {
    let Some(top) = top_node else { return Vec::new() };
    let mut imgs = Vec::new();
    for img in doc.descendants_by_tag(top, "img") {
        let src = ["src", "data-src", "data-lazy-src"]
            .iter()
            .find_map(|&attr| doc.attr(img, attr).filter(|v| !v.is_empty()));
        let Some(src) = src else { continue };
        if is_junk_image(src) {
            continue;
        }
        let parse_dim = |name: &str| -> Option<i64> {
            let raw = doc.attr(img, name);
            let value = match raw {
                Some(v) if !v.is_empty() => v,
                _ => "0",
            };
            value.trim().parse::<i64>().ok()
        };
        if let (Some(w), Some(h)) = (parse_dim("width"), parse_dim("height")) {
            if w > 0 && w <= 32 && h > 0 && h <= 32 {
                continue;
            }
        }
        let abs = absolutize(src, url);
        if !abs.is_empty() {
            imgs.push(abs);
        }
    }
    dedupe_strings(imgs)
}

fn extract_videos(doc: &Document, top_node: Option<NodeId>) -> Vec<String> {
    let Some(top) = top_node else { return Vec::new() };
    let mut vids: Vec<String> = Vec::new();
    for iframe in doc.descendants_by_tag(top, "iframe") {
        let src = doc.attr(iframe, "src").unwrap_or("");
        if VIDEO_PROVIDERS.iter().any(|p| src.contains(p)) {
            vids.push(src.to_string());
        }
    }
    for video in doc.descendants_by_tag(top, "video") {
        if let Some(src) = doc.attr(video, "src").filter(|s| !s.is_empty()) {
            vids.push(src.to_string());
        }
        for source in doc.descendants_by_tag(video, "source") {
            if let Some(src) = doc.attr(source, "src").filter(|s| !s.is_empty()) {
                vids.push(src.to_string());
            }
        }
    }
    dedupe_strings(vids)
}

pub(crate) fn extract(
    doc: &Document,
    url: Option<&str>,
    needed: &Needed,
    now_unix: i64,
) -> Partial {
    let mut out = Partial::default();
    let mut top_node: Option<NodeId> = None;

    if needed.contains("text") {
        let (text, top) = extract_text(doc);
        top_node = top;
        if !text.is_empty() {
            out.text = Some(text);
        }
    }

    if needed.contains("title") {
        let title = extract_title(doc);
        if !title.is_empty() {
            out.title = Some(title);
        }
    }

    if needed.contains("authors") {
        let authors = authors_from_byline(doc);
        if !authors.is_empty() {
            out.authors = Some(authors);
        }
    }

    if needed.contains("publish_date") {
        if let Some(dt) = pubdate(doc, url, now_unix) {
            out.publish_date = Some(dt);
        }
    }

    if needed.contains("category") {
        if let Some(url) = url.filter(|u| !u.is_empty()) {
            let category = category_from_url(url);
            if !category.is_empty() {
                out.category = Some(category);
            }
        }
    }

    if needed.contains("description") {
        if top_node.is_none() {
            top_node = get_best_node(doc);
        }
        if let Some(top) = top_node {
            if let Some(first_p) = doc.descendants_by_tag(top, "p").into_iter().next() {
                let txt = doc.text_content(first_p);
                let trimmed = txt.trim();
                if trimmed.chars().count() > 40 {
                    out.description = Some(take_first_chars(trimmed, 300));
                }
            }
        }
    }

    if needed.contains("site_name") {
        if let Some(url_str) = url.filter(|u| !u.is_empty()) {
            if let Some(parsed) = url::parse(url_str) {
                let netloc = parsed.netloc().replace("www.", "");
                if !netloc.is_empty() {
                    let first = netloc.split('.').next().unwrap_or("");
                    if !first.is_empty() {
                        out.site_name = Some(title_case(first));
                    }
                }
            }
        }
    }

    if needed.contains("language") {
        if let Some(lang) = root_lang(doc) {
            let short = take_first_chars(&lang, 2);
            if !short.is_empty() {
                out.language = Some(short);
            }
        }
    }

    if needed.contains("canonical") {
        if let Some(url_str) = url.filter(|u| !u.is_empty()) {
            out.canonical = Some(url_str.to_string());
        }
    }

    if needed.contains("top_image") || needed.contains("images") {
        let imgs = extract_images(doc, top_node, url);
        if !imgs.is_empty() {
            if needed.contains("top_image") {
                out.top_image = Some(imgs[0].clone());
            }
            out.images = Some(imgs);
        }
    }

    if needed.contains("videos") {
        let vids = extract_videos(doc, top_node);
        if !vids.is_empty() {
            out.videos = Some(vids);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::common::all_needed;

    const NOW: i64 = 1_785_000_000;

    fn long_article_html() -> String {
        let para1 = "The quick brown fox jumps over the lazy dog while the reporter watches from the corner of the room. \
                     This is a sufficiently long opening paragraph for the heuristic scorer to notice it.";
        let para2 = "Officials said on Tuesday that the new policy would take effect next month and that \
                     residents would be informed through local channels and public notices across the region.";
        format!(
            r#"<html lang="en"><head><title>Headline Here | Example Site</title></head><body>
            <nav><a href="/">Home</a><a href="/world">World</a></nav>
            <article class="story">
              <h1>Headline Here</h1>
              <div class="byline">By Jane Doe and John Smith</div>
              <p>{para1}</p>
              <p>{para2}</p>
              <img src="/img/hero.jpg" width="800" height="450">
              <img src="/img/icon.png" width="16" height="16">
            </article>
            <footer>Copyright</footer>
            </body></html>"#
        )
    }

    #[test]
    fn scores_and_extracts_article_text() {
        let html = long_article_html();
        let doc = Document::parse_html(&html);
        let out = extract(&doc, Some("https://example.com/news/2026/06/01/story"), &all_needed(), NOW);
        let text = out.text.expect("text extracted");
        assert!(text.contains("The quick brown fox"));
        assert!(text.contains("Officials said on Tuesday"));
        assert!(!text.contains("Home"));
        assert!(!text.contains("Copyright"));
        assert_eq!(out.title.as_deref(), Some("Headline Here"));
        assert_eq!(
            out.authors.as_deref(),
            Some(&["Jane Doe".to_string(), "John Smith".to_string()][..])
        );
        assert_eq!(out.publish_date.unwrap().to_iso_utc(), "2026-06-01T00:00:00Z");
        assert_eq!(out.category.as_deref(), Some("News"));
        assert_eq!(out.site_name.as_deref(), Some("Example"));
        assert_eq!(out.language.as_deref(), Some("en"));
        assert_eq!(out.images.as_deref(), Some(&["https://example.com/img/hero.jpg".to_string()][..]));
        assert_eq!(out.top_image.as_deref(), Some("https://example.com/img/hero.jpg"));
        assert_eq!(out.canonical.as_deref(), Some("https://example.com/news/2026/06/01/story"));
        assert!(out.description.is_some());
    }

    #[test]
    fn title_falls_back_to_title_tag_and_trims_site_name() {
        let html = r#"<html><head><title>Live: Team A - Team B recap | Site</title></head>
            <body><p>short</p></body></html>"#;
        let doc = Document::parse_html(html);
        let title = extract_title(&doc);
        assert_eq!(title, "Live: Team A - Team B recap");

        let doc2 = Document::parse_html("<title>A much longer headline than the site - Site</title>");
        assert_eq!(extract_title(&doc2), "A much longer headline than the site");

        let doc3 = Document::parse_html("<title>Headline</title>");
        assert_eq!(extract_title(&doc3), "Headline");

        let doc4 = Document::parse_html("<html><body>no title</body></html>");
        assert_eq!(extract_title(&doc4), "");
    }

    #[test]
    fn pubdate_prefers_time_tag_over_url() {
        let html = r#"<html><body><time datetime="2026-05-05T10:00:00Z">May 5</time></body></html>"#;
        let doc = Document::parse_html(html);
        let dt = pubdate(&doc, Some("https://example.com/2026/01/01/story"), NOW).unwrap();
        assert_eq!(dt.to_iso_utc(), "2026-05-05T10:00:00Z");

        let html2 = "<html><body></body></html>";
        let doc2 = Document::parse_html(html2);
        let dt2 = pubdate(&doc2, Some("https://example.com/2026/01/02/story"), NOW).unwrap();
        assert_eq!(dt2.to_iso_utc(), "2026-01-02T00:00:00Z");
        assert!(pubdate(&doc2, Some("https://example.com/"), NOW).is_none());
    }

    #[test]
    fn category_from_url_skips_numeric_and_short_segments() {
        assert_eq!(category_from_url("https://a.com/us/2026/06/01/tech-news"), "Tech News");
        assert_eq!(category_from_url("https://a.com/2026/06/01/story"), "Story");
        assert_eq!(category_from_url("https://a.com/"), "");
        assert_eq!(category_from_url("not a url"), "");
    }

    #[test]
    fn byline_splitting_handles_conjunctions() {
        let html = r#"<div class="byline">By Jane Doe, John Smith and Priya Nair et Ravi Kumar</div>"#;
        let doc = Document::parse_html(html);
        assert_eq!(
            authors_from_byline(&doc),
            vec!["Jane Doe", "John Smith", "Priya Nair", "Ravi Kumar"]
        );
    }

    #[test]
    fn byline_with_comma_splits_into_separate_names() {
        // Mirrors Python: role suffixes are only stripped when attached to
        // the name with a separator, so a comma-split "Staff Writer" part
        // survives cleaning.
        let html = r#"<span class="author">Jane Doe, Staff Writer</span>"#;
        let doc = Document::parse_html(html);
        assert_eq!(authors_from_byline(&doc), vec!["Jane Doe", "Staff Writer"]);

        let html2 = r#"<span class="author">Jane Doe - Staff Writer</span>"#;
        let doc2 = Document::parse_html(html2);
        assert_eq!(authors_from_byline(&doc2), vec!["Jane Doe"]);
    }

    #[test]
    fn fallback_text_uses_long_paragraphs_or_lines() {
        let p = "x".repeat(130);
        let html = format!("<html><body><p>{p}</p><p>{p} y</p></body></html>");
        let doc = Document::parse_html(&html);
        let text = fallback_text(&doc);
        assert!(text.contains("\n\n"));
        assert_eq!(text.split("\n\n").count(), 2);

        // A wrapper div contributes its own (longer) text as well, because
        // the XPath is `.//p | .//div` and both match in document order.
        let wrapped = format!("<html><body><div><p>{p}</p><p>{p} y</p></div></body></html>");
        let doc_wrapped = Document::parse_html(&wrapped);
        assert_eq!(fallback_text(&doc_wrapped).split("\n\n").count(), 3);

        let html2 = "<html><body><div>Line one<br>Line two</div></body></html>";
        let doc2 = Document::parse_html(html2);
        let text2 = fallback_text(&doc2);
        assert!(text2.contains("Line one"));
    }

    #[test]
    fn short_content_returns_empty_text_when_fallback_empty() {
        let doc = Document::parse_html("<html><body><p>tiny</p></body></html>");
        let out = extract(&doc, None, &all_needed(), NOW);
        assert!(out.text.as_deref().unwrap_or("").len() < 50);
    }

    #[test]
    fn videos_from_iframes_and_video_tags() {
        let html = r#"<article><h1>T</h1><p>Some long text that will be considered content for scoring. It has the and for that this with from words in it to reach a score. More sentences here and there to make it longer so that extraction picks it up as the main article body of the page.</p>
            <iframe src="https://www.youtube.com/embed/abc"></iframe>
            <iframe src="https://ads.example.com/frame"></iframe>
            <video src="https://cdn.example/v.mp4"><source src="https://cdn.example/v.webm"></video>
            </article>"#;
        let doc = Document::parse_html(html);
        let out = extract(&doc, None, &all_needed(), NOW);
        assert_eq!(
            out.videos.as_deref(),
            Some(
                &[
                    "https://www.youtube.com/embed/abc".to_string(),
                    "https://cdn.example/v.mp4".to_string(),
                    "https://cdn.example/v.webm".to_string()
                ][..]
            )
        );
    }

    #[test]
    fn tiny_dimension_images_are_skipped() {
        let html = r#"<article><p>This is a reasonably long paragraph with the and for that this with from words to score well. Another sentence adds more words so the scorer selects this paragraph as content for the article page.</p>
            <img src="https://a.com/tiny.jpg" width="16" height="16">
            <img src="https://a.com/real.jpg" width="800" height="600">
            <img src="https://a.com/weird.jpg" width="auto" height="100">
            </article>"#;
        let doc = Document::parse_html(html);
        let out = extract(&doc, None, &all_needed(), NOW);
        assert_eq!(
            out.images.as_deref(),
            Some(&["https://a.com/real.jpg".to_string(), "https://a.com/weird.jpg".to_string()][..])
        );
    }
}

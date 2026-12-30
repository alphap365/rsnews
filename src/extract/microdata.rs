//! Schema.org microdata strategy (`itemscope`/`itemtype`/`itemprop`).
//!
//! Trafilatura and newspaper read microdata alongside JSON-LD because
//! many CMS templates emit only microdata for author/date/headline,
//! which OpenGraph misses. Runs after JSON-LD, before OpenGraph, and
//! fills only still-needed fields.

use crate::html::{Document, NodeId};

use super::common::{
    absolutize, clean_author_name, dedupe_strings, is_junk_image, valid_date, Needed, Partial,
};

const ARTICLE_TYPES: &[&str] = &[
    "/NewsArticle",
    "/Article",
    "/BlogPosting",
    "/ScholarlyArticle",
    "/Report",
    "/Blog",
    "/WebPage",
];

fn collapse(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn scope_rank(doc: &Document, id: NodeId) -> Option<usize> {
    if doc.attr(id, "itemscope").is_none() {
        return None;
    }
    let itemtype = doc.attr(id, "itemtype")?;
    ARTICLE_TYPES
        .iter()
        .position(|needle| itemtype.contains(needle))
}

fn find_scope(doc: &Document) -> Option<NodeId> {
    let mut best: Option<(usize, NodeId)> = None;
    for id in doc.iter() {
        if !doc.node(id).is_element() {
            continue;
        }
        if let Some(rank) = scope_rank(doc, id) {
            if best.is_none_or(|(rank_best, _)| rank < rank_best) {
                best = Some((rank, id));
            }
        }
    }
    if let Some((_, id)) = best {
        return Some(id);
    }
    // Fallback: any scope carrying article-ish properties.
    for id in doc.iter() {
        if !doc.node(id).is_element() || doc.attr(id, "itemscope").is_none() {
            continue;
        }
        let has_article_prop = doc.descendants(id).iter().any(|desc| {
            doc.attr(*desc, "itemprop").is_some_and(|props| {
                props
                    .split_whitespace()
                    .any(|prop| matches!(prop, "headline" | "datePublished" | "articleBody"))
            })
        });
        if has_article_prop {
            return Some(id);
        }
    }
    None
}

/// Microdata value resolution (simplified): `content` attribute, then
/// tag-specific attributes (meta/time/a/img), then collapsed text.
fn prop_value(doc: &Document, id: NodeId) -> String {
    if let Some(content) = doc.attr(id, "content") {
        return collapse(content);
    }
    match doc.tag(id) {
        Some("meta") => doc.attr(id, "content").map(collapse).unwrap_or_default(),
        Some("time") => doc
            .attr(id, "datetime")
            .map(str::to_string)
            .unwrap_or_else(|| collapse(&doc.text_content(id))),
        Some("a") | Some("link") => doc.attr(id, "href").map(collapse).unwrap_or_default(),
        Some("img") => doc.attr(id, "src").map(collapse).unwrap_or_default(),
        _ => collapse(&doc.text_content(id)),
    }
}

fn prop_nodes(doc: &Document, scope: NodeId, prop: &str) -> Vec<NodeId> {
    doc.descendants(scope)
        .into_iter()
        .filter(|desc| {
            doc.attr(*desc, "itemprop")
                .is_some_and(|props| props.split_whitespace().any(|p| p == prop))
        })
        .collect()
}

fn first_prop(doc: &Document, scope: NodeId, prop: &str) -> Option<String> {
    prop_nodes(doc, scope, prop)
        .into_iter()
        .map(|id| prop_value(doc, id))
        .find(|value| !value.is_empty())
}

fn author_names(doc: &Document, scope: NodeId) -> Vec<String> {
    let mut names = Vec::new();
    for node in prop_nodes(doc, scope, "author") {
        // Nested Person scope: prefer its `name` property.
        let raw = if doc.attr(node, "itemscope").is_some() {
            first_prop(doc, node, "name")
        } else {
            None
        };
        let raw = raw.unwrap_or_else(|| prop_value(doc, node));
        if let Some(name) = clean_author_name(&raw) {
            names.push(name);
        }
    }
    dedupe_strings(names)
}

pub(crate) fn extract(
    doc: &Document,
    url: Option<&str>,
    needed: &Needed,
    now_unix: i64,
) -> Partial {
    let mut out = Partial::default();
    let Some(scope) = find_scope(doc) else {
        return out;
    };

    if needed.contains("title") {
        if let Some(title) = first_prop(doc, scope, "headline")
            .or_else(|| first_prop(doc, scope, "name"))
        {
            out.title = Some(title);
        }
    }

    if needed.contains("authors") {
        let names = author_names(doc, scope);
        if !names.is_empty() {
            out.authors = Some(names);
        }
    }

    if needed.contains("publish_date") {
        for prop in ["datePublished", "dateCreated"] {
            if let Some(raw) = first_prop(doc, scope, prop) {
                if let Some(date) = valid_date(&raw, now_unix) {
                    out.publish_date = Some(date);
                    break;
                }
            }
        }
    }

    if needed.contains("description") {
        if let Some(description) = first_prop(doc, scope, "description") {
            out.description = Some(description);
        }
    }

    if needed.contains("top_image") || needed.contains("images") {
        let raw = first_prop(doc, scope, "image")
            .or_else(|| first_prop(doc, scope, "thumbnailUrl"));
        if let Some(raw) = raw {
            let absolute = absolutize(&raw, url);
            if !absolute.is_empty() && !is_junk_image(&absolute) {
                out.images = Some(vec![absolute.clone()]);
                out.top_image = Some(absolute);
            }
        }
    }

    if needed.contains("keywords") {
        if let Some(raw) = first_prop(doc, scope, "keywords") {
            let keywords = dedupe_strings(
                raw.split(',')
                    .map(|part| part.trim().to_string())
                    .filter(|part| !part.is_empty())
                    .collect(),
            );
            if !keywords.is_empty() {
                out.keywords = Some(keywords);
            }
        }
    }

    if needed.contains("text") {
        if let Some(node) = prop_nodes(doc, scope, "articleBody").into_iter().next() {
            let body = doc.text_content(node).trim().to_string();
            // Same floor as the heuristic strategy: shorter snippets
            // are teasers, not article bodies.
            if body.chars().count() >= 200 {
                out.text = Some(body);
            }
        }
    }

    out
}

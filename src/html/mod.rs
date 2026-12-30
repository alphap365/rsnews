//! HTML document facade over `scraper` (html5ever).
//!
//! Parsing/tree-construction/entities are html5ever's (spec-compliant:
//! implied html/head/body, misnesting recovery, raw-text elements). We
//! flatten its tree into our flat arena (`Vec<Node>`, `NodeId` = index)
//! so the extraction traversal code keeps its simple, borrow-friendly
//! API (`by_tag`, `attr`, `text_content`, parent/child walks).
//!
//! XML is no longer parsed through this module — feeds go through
//! `feed-rs` (see `feeds::rss`). Comments/doctype nodes are dropped
//! during flattening; text nodes keep document order.
//!
//! This facade is a migration step: extraction may later move to native
//! scraper `ElementRef` traversal, at which point `NodeId` goes away.

pub type NodeId = usize;

#[derive(Clone, Debug, Default)]
pub struct Node {
    /// `Some(tag)` for elements, `None` for text nodes.
    pub tag: Option<String>,
    /// Text payload for text nodes.
    pub text: String,
    pub attrs: Vec<(String, String)>,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
}

impl Node {
    pub fn is_element(&self) -> bool {
        self.tag.is_some()
    }

    pub fn is_text(&self) -> bool {
        self.tag.is_none() && self.children.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    pub(crate) nodes: Vec<Node>,
    pub(crate) root: NodeId,
}

impl Default for Document {
    fn default() -> Self {
        Document { nodes: vec![Node::default()], root: 0 }
    }
}

impl Document {
    /// Parse HTML with html5ever tree construction (tag-soup recovery per spec).
    pub fn parse_html(input: &str) -> Self {
        let parsed = scraper::Html::parse_document(input);
        let mut nodes = vec![Node::default()]; // synthetic root at 0
        let mut stack = Vec::new();
        for child in parsed.tree.root().children().collect::<Vec<_>>().into_iter().rev() {
            stack.push((child, 0usize));
        }
        while let Some((node_ref, parent)) = stack.pop() {
            match node_ref.value() {
                scraper::Node::Element(element) => {
                    let id = nodes.len();
                    nodes.push(Node {
                        tag: Some(element.name.local.to_string()),
                        text: String::new(),
                        attrs: element
                            .attrs
                            .iter()
                            .map(|(name, value)| (name.local.to_string(), value.to_string()))
                            .collect(),
                        parent: Some(parent),
                        children: Vec::new(),
                    });
                    nodes[parent].children.push(id);
                    for child in node_ref.children().collect::<Vec<_>>().into_iter().rev() {
                        stack.push((child, id));
                    }
                }
                scraper::Node::Text(text) => {
                    let id = nodes.len();
                    nodes.push(Node {
                        tag: None,
                        text: text.text.to_string(),
                        attrs: Vec::new(),
                        parent: Some(parent),
                        children: Vec::new(),
                    });
                    nodes[parent].children.push(id);
                }
                // Document/Fragment/Doctype/Comment: no arena node; hoist
                // any children (e.g. template contents) to the parent.
                _ => {
                    for child in node_ref.children().collect::<Vec<_>>().into_iter().rev() {
                        stack.push((child, parent));
                    }
                }
            }
        }
        Document { nodes, root: 0 }
    }

    pub fn root(&self) -> NodeId {
        self.root
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() <= 1
    }

    pub fn tag(&self, id: NodeId) -> Option<&str> {
        self.nodes[id].tag.as_deref()
    }

    pub fn is_tag(&self, id: NodeId, tag: &str) -> bool {
        self.nodes[id].tag.as_deref() == Some(tag)
    }

    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.nodes[id]
            .attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// Copy of the `class` attribute, split on whitespace.
    pub fn class_list(&self, id: NodeId) -> Vec<&str> {
        self.attr(id, "class")
            .map(|c| c.split_whitespace().collect())
            .unwrap_or_default()
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id].parent
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.nodes[id].children
    }

    /// All element/text nodes except the synthetic root, in document order.
    pub fn iter(&self) -> impl Iterator<Item = NodeId> {
        1..self.nodes.len()
    }

    pub fn by_tag(&self, tag: &str) -> Vec<NodeId> {
        self.iter().filter(|&id| self.is_tag(id, tag)).collect()
    }

    /// Elements matching `tag` (if given) whose `attr` equals `value`.
    pub fn by_attr(&self, tag: Option<&str>, attr: &str, value: &str) -> Vec<NodeId> {
        self.iter()
            .filter(|&id| {
                self.nodes[id].is_element()
                    && tag.is_none_or(|t| self.is_tag(id, t))
                    && self.attr(id, attr) == Some(value)
            })
            .collect()
    }

    /// Elements whose `attr` contains `needle` (the XPath `contains(@x, y)`).
    pub fn by_attr_contains(&self, tag: Option<&str>, attr: &str, needle: &str) -> Vec<NodeId> {
        self.iter()
            .filter(|&id| {
                self.nodes[id].is_element()
                    && tag.is_none_or(|t| self.is_tag(id, t))
                    && self.attr(id, attr).is_some_and(|v| v.contains(needle))
            })
            .collect()
    }

    /// Elements whose `class` attribute contains `needle` as a substring.
    /// Matches the Python code's `contains(@class, '...')` XPath semantics.
    pub fn by_class_contains(&self, tag: Option<&str>, needle: &str) -> Vec<NodeId> {
        self.by_attr_contains(tag, "class", needle)
    }

    /// Descendants of `id` in document order, excluding `id` itself.
    pub fn descendants(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.nodes[id].children.iter().rev().copied().collect();
        while let Some(current) = stack.pop() {
            out.push(current);
            for &child in self.nodes[current].children.iter().rev() {
                stack.push(child);
            }
        }
        out
    }

    /// Descendant elements with the given tag.
    pub fn descendants_by_tag(&self, id: NodeId, tag: &str) -> Vec<NodeId> {
        self.descendants(id)
            .into_iter()
            .filter(|&n| self.is_tag(n, tag))
            .collect()
    }

    /// Text of a node and its descendants, skipping script/style content.
    pub fn text_content(&self, id: NodeId) -> String {
        self.collect_text(id, true)
    }

    /// Text including `<script>`/`<style>` bodies (needed for JSON-LD).
    pub fn raw_text(&self, id: NodeId) -> String {
        self.collect_text(id, false)
    }

    fn collect_text(&self, id: NodeId, skip_raw: bool) -> String {
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(nid) = stack.pop() {
            let node = &self.nodes[nid];
            if node.is_text() {
                out.push_str(&node.text);
                continue;
            }
            if skip_raw
                && node.tag.as_deref().is_some_and(|tag| {
                    matches!(tag, "script" | "style" | "noscript" | "template" | "svg")
                })
            {
                continue;
            }
            for &child in node.children.iter().rev() {
                stack.push(child);
            }
        }
        out
    }

    /// True when `id` or any ancestor has one of the given tags.
    pub fn has_ancestor(&self, id: NodeId, tags: &[&str]) -> bool {
        let mut current = Some(id);
        while let Some(n) = current {
            if self.nodes[n].tag.as_deref().is_some_and(|t| tags.contains(&t)) {
                return true;
            }
            current = self.nodes[n].parent;
        }
        false
    }

    /// Depth-first pre-order walk of every node id (including root).
    pub fn walk(&self) -> Vec<NodeId> {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![self.root];
        while let Some(n) = stack.pop() {
            out.push(n);
            for &child in self.nodes[n].children.iter().rev() {
                stack.push(child);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple_tree() {
        let doc = Document::parse_html("<html><body><h1>Title</h1><p>Hello <b>world</b>!</p></body></html>");
        assert_eq!(doc.by_tag("h1").len(), 1);
        let h1 = doc.by_tag("h1")[0];
        assert_eq!(doc.text_content(h1), "Title");
        let p = doc.by_tag("p")[0];
        assert_eq!(doc.text_content(p), "Hello world!");
    }

    #[test]
    fn void_elements_do_not_nest() {
        // <hr> closes <p> per HTML rules, so keep it outside to check the
        // void-element handling inside the paragraph.
        let doc = Document::parse_html("<p>a<br>b<img src=x>c</p><hr>");
        let p = doc.by_tag("p")[0];
        let p_children: Vec<&str> = doc
            .children(p)
            .iter()
            .filter_map(|&c| doc.tag(c))
            .collect();
        assert_eq!(p_children, vec!["br", "img"]);
        assert_eq!(doc.by_tag("hr").len(), 1);
        assert_eq!(doc.text_content(p), "abc");
    }

    #[test]
    fn implicit_close_p_and_li() {
        let doc = Document::parse_html("<p>one<p>two<ul><li>a<li>b</ul>");
        assert_eq!(doc.by_tag("p").len(), 2);
        assert_eq!(doc.by_tag("li").len(), 2);
    }

    #[test]
    fn mismatched_end_tags_are_tolerated() {
        let doc = Document::parse_html("<div><p>hello</div><p>next");
        let p = doc.by_tag("p");
        assert_eq!(p.len(), 2);
        assert_eq!(doc.text_content(p[0]), "hello");
        assert_eq!(doc.text_content(p[1]), "next");
    }

    #[test]
    fn stray_closers_are_ignored() {
        let doc = Document::parse_html("</div>text<span>x</span>");
        assert_eq!(doc.by_tag("span").len(), 1);
        let body_text: String = doc.by_tag("p").iter().map(|&p| doc.text_content(p)).collect();
        assert!(body_text.is_empty());
    }

    #[test]
    fn comments_and_doctype_are_skipped() {
        let doc = Document::parse_html("<!DOCTYPE html><!-- secret --><p>visible</p>");
        let p = doc.by_tag("p")[0];
        assert_eq!(doc.text_content(p), "visible");
        assert!(!doc.text_content(doc.root()).contains("secret"));
    }

    #[test]
    fn attributes_quoted_unquoted_and_entities() {
        let doc = Document::parse_html(
            r#"<meta property="og:title" content="A &amp; B"><a href=/x data-id='7' disabled>x</a>"#,
        );
        let metas = doc.by_attr(Some("meta"), "property", "og:title");
        assert_eq!(metas.len(), 1);
        assert_eq!(doc.attr(metas[0], "content"), Some("A & B"));
        let a = doc.by_tag("a")[0];
        assert_eq!(doc.attr(a, "href"), Some("/x"));
        assert_eq!(doc.attr(a, "data-id"), Some("7"));
        assert_eq!(doc.attr(a, "disabled"), Some(""));
    }

    #[test]
    fn class_contains_query() {
        let doc = Document::parse_html(r#"<div class="story-content main">x</div><div class="sidebar">y</div>"#);
        let found = doc.by_class_contains(Some("div"), "content");
        assert_eq!(found.len(), 1);
        assert_eq!(doc.text_content(found[0]), "x");
    }

    #[test]
    fn text_content_skips_scripts_but_raw_text_keeps_them() {
        let doc = Document::parse_html("<p>a<script>var x=1;</script>b<style>p{}</style></p>");
        let p = doc.by_tag("p")[0];
        assert_eq!(doc.text_content(p), "ab");
        assert_eq!(doc.raw_text(p), "avar x=1;bp{}");
    }

    #[test]
    fn nested_elements_keep_parent_links() {
        let doc = Document::parse_html("<div><span><b>x</b></span></div>");
        let b = doc.by_tag("b")[0];
        let span = doc.parent(b).unwrap();
        assert!(doc.is_tag(span, "span"));
        assert!(doc.has_ancestor(b, &["div"]));
        assert!(!doc.has_ancestor(b, &["p"]));
    }

    #[test]
    fn unclosed_tag_at_eof_is_kept() {
        let doc = Document::parse_html("<div><p>tail text");
        let p = doc.by_tag("p")[0];
        assert_eq!(doc.text_content(p), "tail text");
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let deep = "<div>".repeat(2000) + "x" + &"</div>".repeat(2000);
        let doc = Document::parse_html(&deep);
        assert!(doc.text_content(doc.root()).contains('x'));
        assert_eq!(doc.by_tag("div").len(), 2000);
    }

    #[test]
    fn non_ascii_text_survives() {
        let doc = Document::parse_html("<p>हिन्दी — café — 日本語</p>");
        let p = doc.by_tag("p")[0];
        assert_eq!(doc.text_content(p), "हिन्दी — café — 日本語");
    }

    #[test]
    fn bare_less_than_is_text() {
        let doc = Document::parse_html("<p>5 < 10 and 2 > 1</p>");
        let p = doc.by_tag("p")[0];
        assert_eq!(doc.text_content(p), "5 < 10 and 2 > 1");
    }
}

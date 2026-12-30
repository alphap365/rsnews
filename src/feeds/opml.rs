//! OPML subscription-list parsing/export — the `listparser` surface:
//! `outline` elements carrying `xmlUrl` are feeds; nested outlines are
//! folders (flattened here, order preserved).

use crate::rsnews::html::Document;

/// One feed entry from an OPML subscription list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeedRef {
    pub title: String,
    pub text: String,
    pub url: String,
    pub site_url: String,
}

pub fn parse_opml(xml: &str) -> Vec<FeedRef> {
    if xml.trim().is_empty() {
        return Vec::new();
    }
    let doc = Document::parse_html(xml);
    let mut feeds = Vec::new();
    for outline in doc.by_tag("outline") {
        // html5ever lowercases attribute names in HTML parsing.
        let url = doc
            .attr(outline, "xmlurl")
            .or_else(|| doc.attr(outline, "xmlUrl"))
            .unwrap_or("")
            .trim()
            .to_string();
        if url.is_empty() {
            continue;
        }
        let text = doc.attr(outline, "text").unwrap_or("").trim().to_string();
        let title = doc.attr(outline, "title").unwrap_or("").trim().to_string();
        feeds.push(FeedRef {
            title: if !title.is_empty() { title } else { text.clone() },
            text,
            url,
            site_url: doc
                .attr(outline, "htmlurl")
                .or_else(|| doc.attr(outline, "htmlUrl"))
                .unwrap_or("")
                .trim()
                .to_string(),
        });
    }
    feeds
}

fn escape_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn to_opml(feeds: &[FeedRef], title: &str) -> String {
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<opml version=\"2.0\">\n");
    out.push_str(&format!("  <head><title>{}</title></head>\n", escape_attr(title)));
    out.push_str("  <body>\n");
    for feed in feeds {
        let label = if !feed.text.is_empty() { &feed.text } else { &feed.title };
        let title_attr = if !feed.title.is_empty() && feed.title != feed.text {
            format!(" title=\"{}\"", escape_attr(&feed.title))
        } else {
            String::new()
        };
        out.push_str(&format!(
            "    <outline text=\"{}\"{} type=\"rss\" xmlUrl=\"{}\" htmlUrl=\"{}\"/>\n",
            escape_attr(label),
            title_attr,
            escape_attr(&feed.url),
            escape_attr(&feed.site_url),
        ));
    }
    out.push_str("  </body>\n</opml>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPML: &str = r#"<?xml version="1.0"?>
<opml version="2.0"><head><title>Subs</title></head><body>
  <outline text="Tech">
    <outline text="Example Tech" title="Example Tech Daily" type="rss" xmlUrl="https://example.com/tech.xml" htmlUrl="https://example.com/"/>
  </outline>
  <outline text="World News" type="rss" xmlUrl="https://example.com/world.xml"/>
  <outline text="Folder only"/>
</body></opml>"#;

    #[test]
    fn parses_nested_opml() {
        let feeds = parse_opml(OPML);
        assert_eq!(feeds.len(), 2);
        assert_eq!(feeds[0].title, "Example Tech Daily");
        assert_eq!(feeds[0].url, "https://example.com/tech.xml");
        assert_eq!(feeds[0].site_url, "https://example.com/");
        assert_eq!(feeds[1].text, "World News");
    }

    #[test]
    fn roundtrip_export() {
        let feeds = parse_opml(OPML);
        let exported = to_opml(&feeds, "My Subs");
        assert!(exported.contains("<opml version=\"2.0\">"));
        let reparsed = parse_opml(&exported);
        assert_eq!(reparsed, feeds);
    }
}

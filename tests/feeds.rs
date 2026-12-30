//! Integration tests for feed and OPML parsing (offline).

use rsnews::feeds::opml::{parse_opml, to_opml, FeedRef};
use rsnews::feeds::rss::parse_feed;

const RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>Example Feed</title>
    <link>https://example.com</link>
    <description>Example news feed</description>
    <item>
      <title>First Story</title>
      <link>https://example.com/first</link>
      <description>First story description.</description>
      <pubDate>Mon, 01 Jun 2026 10:00:00 GMT</pubDate>
      <author>Jane Doe</author>
    </item>
    <item>
      <title>Second Story</title>
      <link>https://example.com/second</link>
      <description>Second story description.</description>
    </item>
  </channel>
</rss>"#;

#[test]
fn parses_rss_items() {
    let feed = parse_feed(RSS);
    assert_eq!(feed.title, "Example Feed");
    assert_eq!(feed.entries.len(), 2);
    assert_eq!(feed.entries[0].title, "First Story");
    assert_eq!(feed.entries[0].link, "https://example.com/first");
    assert!(feed.entries[0].published.contains("2026"));
    assert_eq!(feed.entries[1].title, "Second Story");
}

#[test]
fn parses_atom_feed() {
    let atom = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom Feed</title>
  <entry>
    <title>Atom Story</title>
    <link href="https://example.com/atom-story"/>
    <id>urn:uuid:1234</id>
    <updated>2026-06-01T10:00:00Z</updated>
    <summary>An Atom entry summary.</summary>
    <author><name>John Smith</name></author>
  </entry>
</feed>"#;
    let feed = parse_feed(atom);
    assert_eq!(feed.title, "Atom Feed");
    assert_eq!(feed.entries.len(), 1);
    assert_eq!(feed.entries[0].title, "Atom Story");
    assert_eq!(feed.entries[0].link, "https://example.com/atom-story");
}

#[test]
fn opml_round_trip() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0">
  <head><title>My Feeds</title></head>
  <body>
    <outline text="Tech" title="Tech">
      <outline type="rss" text="Example Tech" title="Example Tech"
               xmlUrl="https://example.com/tech.xml" htmlUrl="https://example.com/tech"/>
    </outline>
    <outline type="rss" text="World" title="World"
             xmlUrl="https://example.com/world.xml"/>
  </body>
</opml>"#;
    let feeds = parse_opml(xml);
    assert_eq!(feeds.len(), 2);
    assert_eq!(feeds[0].url, "https://example.com/tech.xml");
    assert_eq!(feeds[0].title, "Example Tech");
    assert_eq!(feeds[1].url, "https://example.com/world.xml");

    let exported = to_opml(&feeds, "Exported");
    assert!(exported.contains("Exported"));
    assert!(exported.contains("https://example.com/tech.xml"));

    let reparsed = parse_opml(&exported);
    let expected: Vec<FeedRef> = feeds
        .iter()
        .map(|f| FeedRef {
            title: f.title.clone(),
            text: f.text.clone(),
            url: f.url.clone(),
            site_url: f.site_url.clone(),
        })
        .collect();
    assert_eq!(reparsed, expected);
}

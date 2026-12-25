//! RSS 2.0 / Atom / RDF / JSON Feed parsing via the `feed-rs` crate.
//!
//! `feed-rs` produces a common model over all feed formats; we map it onto
//! the small `Feed`/`FeedEntry` structs the rest of `feeds` already uses.
//! Posture matches Python's `feedparser`: malformed input yields an empty
//! feed, never an error/panic. Timestamps are normalized to RFC 2822
//! (`Wed, 02 Oct 2002 13:00:00 GMT` / `+0530`) so `Article.published`
//! keeps the shape downstream code and tests expect.
//!
//! Known loss: feed-rs's RSS parser does not expose the `<source>`
//! element, so `FeedEntry.source` is empty for RSS items (Atom `<source>`
//! does map). Downstream fallbacks (feed title, title-suffix publisher)
//! cover Google News items.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FeedEntry {
    pub title: String,
    pub link: String,
    /// Raw description/summary (may contain HTML).
    pub description: String,
    /// RFC 2822 timestamp string, empty when the feed carried none.
    pub published: String,
    pub source: String,
    pub author: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feed {
    pub title: String,
    pub entries: Vec<FeedEntry>,
}

fn format_rfc2822(zoned: &jiff::ZonedDateTime) -> String {
    let date = zoned.date();
    let time = zoned.time();
    let weekday = match date.weekday() {
        jiff::civil::Weekday::Monday => "Mon",
        jiff::civil::Weekday::Tuesday => "Tue",
        jiff::civil::Weekday::Wednesday => "Wed",
        jiff::civil::Weekday::Thursday => "Thu",
        jiff::civil::Weekday::Friday => "Fri",
        jiff::civil::Weekday::Saturday => "Sat",
        jiff::civil::Weekday::Sunday => "Sun",
    };
    let month = match date.month() {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    let base = format!(
        "{weekday}, {:02} {month} {:04} {:02}:{:02}:{:02}",
        date.day(),
        date.year(),
        time.hour(),
        time.minute(),
        time.second()
    );
    let offset_secs = zoned.offset().seconds();
    if offset_secs == 0 {
        format!("{base} GMT")
    } else {
        let sign = if offset_secs < 0 { '-' } else { '+' };
        let off = offset_secs.abs();
        format!("{base} {sign}{:02}{:02}", off / 3600, (off % 3600) / 60)
    }
}

fn entry_link(entry: &feed_rs::model::Entry) -> Option<String> {
    let preferred = entry
        .links
        .iter()
        .find(|link| link.rel.as_deref().is_none_or(|rel| rel.eq_ignore_ascii_case("alternate")))
        .or_else(|| entry.links.first());
    if let Some(link) = preferred.map(|link| link.href.trim().to_string()).filter(|href| !href.is_empty()) {
        return Some(link);
    }
    // Atom entries sometimes carry the URL only in <id>.
    if entry.id.starts_with("http://") || entry.id.starts_with("https://") {
        return Some(entry.id.clone());
    }
    None
}

fn convert_entry(entry: feed_rs::model::Entry) -> Option<FeedEntry> {
    let link = entry_link(&entry)?;
    let title = entry
        .title
        .as_ref()
        .map(|text| text.content.trim().to_string())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "No title".to_string());
    let description = entry
        .summary
        .as_ref()
        .map(|text| text.content.clone())
        .or_else(|| entry.content.as_ref().and_then(|content| content.body.clone()))
        .unwrap_or_default();
    let published = entry
        .published
        .as_ref()
        .or(entry.updated.as_ref())
        .map(format_rfc2822)
        .unwrap_or_default();
    let author = entry
        .authors
        .first()
        .and_then(|person| person.name.clone())
        .unwrap_or_default();
    Some(FeedEntry {
        title,
        link,
        description,
        published,
        source: entry.source.clone().unwrap_or_default(),
        author,
    })
}

/// Parse an RSS, Atom, RDF, or JSON feed document. Never fails.
pub fn parse_feed(xml: &str) -> Feed {
    if xml.trim().is_empty() {
        return Feed::default();
    }
    let Ok(parsed) = feed_rs::parser::parse(xml.as_bytes()) else {
        return Feed::default();
    };
    Feed {
        title: parsed.title.map(|text| text.content).unwrap_or_default(),
        entries: parsed.entries.into_iter().filter_map(convert_entry).collect(),
    }
}

/// Common HTML meta/title extraction fallback for feeds without titles.
pub fn first_nonempty<'a>(a: &'a str, b: &'a str) -> &'a str {
    if a.trim().is_empty() { b } else { a }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/">
<channel>
  <title>Example News</title>
  <link>https://example.com/</link>
  <item>
    <title>First headline</title>
    <link>https://example.com/first</link>
    <pubDate>Wed, 02 Oct 2002 13:00:00 GMT</pubDate>
    <description><![CDATA[<p>First &amp; best description</p>]]></description>
    <source url="https://example.com">Example News</source>
  </item>
  <item>
    <title>Second headline</title>
    <link>https://example.com/second</link>
    <description>Plain summary</description>
    <content:encoded><![CDATA[<b>Body</b> text]]></content:encoded>
  </item>
</channel>
</rss>"#;

    #[test]
    fn parses_rss_items() {
        let feed = parse_feed(RSS);
        assert_eq!(feed.title, "Example News");
        assert_eq!(feed.entries.len(), 2);
        assert_eq!(feed.entries[0].title, "First headline");
        assert_eq!(feed.entries[0].link, "https://example.com/first");
        assert_eq!(feed.entries[0].description, "<p>First &amp; best description</p>");
        assert_eq!(feed.entries[0].published, "Wed, 02 Oct 2002 13:00:00 GMT");
        assert_eq!(feed.entries[0].source, ""); // <source> not exposed by feed-rs (see module docs)
        assert_eq!(feed.entries[1].title, "Second headline");
    }

    const ATOM: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom Example</title>
  <entry>
    <title>Atom headline</title>
    <link rel="alternate" href="https://example.com/atom1"/>
    <published>2026-08-01T10:00:00Z</published>
    <summary>Short summary</summary>
    <author><name>Jane Doe</name></author>
  </entry>
  <entry>
    <title>Fallback link</title>
    <id>https://example.com/atom2</id>
    <updated>2026-08-01T11:00:00Z</updated>
  </entry>
</feed>"#;

    #[test]
    fn parses_atom_entries() {
        let feed = parse_feed(ATOM);
        assert_eq!(feed.title, "Atom Example");
        assert_eq!(feed.entries.len(), 2);
        assert_eq!(feed.entries[0].link, "https://example.com/atom1");
        // Normalized to RFC 2822 (same instant as the ISO input).
        assert_eq!(feed.entries[0].published, "Sat, 01 Aug 2026 10:00:00 GMT");
        assert_eq!(feed.entries[0].description, "Short summary");
        assert_eq!(feed.entries[0].author, "Jane Doe");
        assert_eq!(feed.entries[1].link, "https://example.com/atom2");
    }

    #[test]
    fn missing_title_defaults_and_missing_link_is_skipped() {
        let xml = "<rss><channel><item><link>https://a.com/x</link></item>\
                   <item><title>No link</title></item></channel></rss>";
        let feed = parse_feed(xml);
        assert_eq!(feed.entries.len(), 1);
        assert_eq!(feed.entries[0].title, "No title");
    }

    #[test]
    fn rdf_items_at_root_level() {
        let xml = r#"<rdf:RDF xmlns:rdf="x" xmlns="http://purl.org/rss/1.0/">
            <channel><title>RDF Feed</title></channel>
            <item><title>RDF item</title><link>https://a.com/rdf</link></item>
        </rdf:RDF>"#;
        let feed = parse_feed(xml);
        assert_eq!(feed.entries.len(), 1);
        assert_eq!(feed.entries[0].link, "https://a.com/rdf");
    }

    #[test]
    fn malformed_and_empty_inputs_do_not_panic() {
        assert!(parse_feed("").entries.is_empty());
        assert!(parse_feed("<rss><channel><item>").entries.is_empty());
        assert!(parse_feed("not xml at all").entries.is_empty());
        assert!(parse_feed("{\"json\": true}").entries.is_empty());
    }

    #[test]
    fn source_title_attribute_fallback() {
        let xml = r#"<rss><channel><item><title>T</title><link>https://a/x</link>
            <source url="https://a"/></item></channel></rss>"#;
        let feed = parse_feed(xml);
        assert_eq!(feed.entries[0].source, "");
    }
}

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
//!
//! Images are mapped from feed-rs media data (`media:content`, image
//! enclosures, `media:thumbnail`, Atom enclosure links); when an item
//! carries none of those, the first `<img>` in its summary/content is used.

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
    /// Best available image for the item: image `media:content`, image
    /// enclosure, `media:thumbnail`, Atom enclosure link, or — when none of
    /// those exist — the first `<img>` in the description/content.
    pub top_image: Option<String>,
    /// All images found for the item, in priority order (`top_image` first).
    pub images: Vec<String>,
}

impl FeedEntry {
    /// `(top_image, images)` for [`crate::rsnews::model::Article`], with
    /// `top_image` guaranteed present as the first entry of `images`.
    /// Tolerates manually-built entries that set only one of the two.
    pub(crate) fn image_fields(&self) -> (Option<String>, Vec<String>) {
        let mut images = self.images.clone();
        if let Some(top) = &self.top_image {
            if !images.iter().any(|image| image == top) {
                images.insert(0, top.clone());
            }
        }
        let top_image = self.top_image.clone().or_else(|| images.first().cloned());
        (top_image, images)
    }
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

const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "avif", "bmp", "svg", "ico",
];

/// Whether the URL path (query/fragment stripped) ends in an image extension.
fn is_image_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let last = path.rsplit('/').next().unwrap_or(path);
    match last.rsplit_once('.') {
        // Require a non-empty stem so a bare ".jpg" segment does not count.
        Some((stem, ext)) => {
            !stem.is_empty()
                && IMAGE_EXTENSIONS
                    .iter()
                    .any(|known| ext.eq_ignore_ascii_case(known))
        }
        None => false,
    }
}

/// Whether media with this MIME type (when known) and URL is an image.
/// An explicit non-image type wins; a missing/generic type falls back to
/// the URL extension (many feeds omit `type` on image enclosures).
fn is_image_content(url: &str, media_type: Option<&str>) -> bool {
    match media_type {
        Some(mime) => {
            let mime = mime
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if mime.starts_with("image/") {
                true
            } else if mime == "application/octet-stream" || mime == "binary/octet-stream" {
                is_image_url(url)
            } else {
                false
            }
        }
        None => is_image_url(url),
    }
}

fn push_image(images: &mut Vec<String>, url: &str) {
    let url = url.trim();
    if !url.is_empty() && !images.iter().any(|existing| existing == url) {
        images.push(url.to_string());
    }
}

/// `<img src>` values in an HTML fragment, resolved against `base_link`.
/// Tracking pixels (`width`/`height` both 1) and `data:` URIs are skipped.
fn img_srcs(html: &str, base_link: &str, images: &mut Vec<String>) {
    if !html.to_ascii_lowercase().contains("<img") {
        return;
    }
    let doc = crate::rsnews::html::Document::parse_html(html);
    let base = crate::rsnews::util::url::parse(base_link);
    for node in doc.by_tag("img") {
        if doc.attr(node, "width") == Some("1") && doc.attr(node, "height") == Some("1") {
            continue;
        }
        let Some(src) = doc.attr(node, "src") else { continue };
        let src = src.trim();
        if src.is_empty() || src.to_ascii_lowercase().starts_with("data:") {
            continue;
        }
        let resolved = match &base {
            Some(base) if crate::rsnews::util::url::parse(src).is_none() => {
                crate::rsnews::util::url::join(base, src)
            }
            _ => src.to_string(),
        };
        push_image(images, &resolved);
    }
}

/// All images carried by a feed-rs entry, in priority order: image
/// `media:content` / image enclosures (feed-rs wraps both into
/// `entry.media`), then `media:thumbnail`s, then Atom enclosure links,
/// then `<img>` tags in the summary/content as a last resort.
fn entry_images(
    entry: &feed_rs::model::Entry,
    link: &str,
    html_fallbacks: &[&str],
) -> Vec<String> {
    let mut images: Vec<String> = Vec::new();
    for media in &entry.media {
        for content in &media.content {
            if let Some(url) = &content.url {
                let mime = content.content_type.as_ref().map(|ct| ct.as_str());
                if is_image_content(url.as_str(), mime) {
                    push_image(&mut images, url.as_str());
                }
            }
        }
    }
    for media in &entry.media {
        for thumbnail in &media.thumbnails {
            push_image(&mut images, &thumbnail.image.uri);
        }
    }
    for link in &entry.links {
        let is_enclosure = link
            .rel
            .as_deref()
            .is_some_and(|rel| rel.eq_ignore_ascii_case("enclosure"));
        if is_enclosure && is_image_content(&link.href, link.media_type.as_deref()) {
            push_image(&mut images, &link.href);
        }
    }
    if images.is_empty() {
        for html in html_fallbacks {
            img_srcs(html, link, &mut images);
        }
    }
    images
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
    let html_fallbacks: Vec<&str> = entry
        .summary
        .as_ref()
        .map(|text| text.content.as_str())
        .into_iter()
        .chain(
            entry
                .content
                .as_ref()
                .and_then(|content| content.body.as_deref()),
        )
        .collect();
    let images = entry_images(&entry, &link, &html_fallbacks);
    let top_image = images.first().cloned();
    Some(FeedEntry {
        title,
        link,
        description,
        published,
        source: entry.source.clone().unwrap_or_default(),
        author,
        top_image,
        images,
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
        // No media/enclosure/<img> in this fixture: both image fields stay empty.
        assert_eq!(feed.entries[0].top_image, None);
        assert!(feed.entries[0].images.is_empty());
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
    fn media_content_becomes_top_image_and_thumbnail_is_second() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/">
<channel><title>Example News</title><link>https://example.com/</link>
<item><title>With media</title><link>https://example.com/a</link>
<description>Body</description>
<media:content url="https://cdn.example.com/a.jpg" type="image/jpeg" width="800" height="600"/>
<media:thumbnail url="https://cdn.example.com/a-thumb.jpg"/>
</item></channel></rss>"#;
        let feed = parse_feed(xml);
        assert_eq!(feed.entries.len(), 1);
        assert_eq!(
            feed.entries[0].top_image.as_deref(),
            Some("https://cdn.example.com/a.jpg")
        );
        assert_eq!(
            feed.entries[0].images,
            vec![
                "https://cdn.example.com/a.jpg",
                "https://cdn.example.com/a-thumb.jpg"
            ]
        );
    }

    #[test]
    fn image_enclosure_becomes_top_image() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0"><channel><title>Example News</title>
<item><title>Typed enclosure</title><link>https://example.com/b</link>
<enclosure url="https://cdn.example.com/b.jpg" type="image/jpeg" length="12345"/>
</item>
<item><title>Untyped png enclosure</title><link>https://example.com/c</link>
<enclosure url="https://cdn.example.com/c.png" length="999"/>
</item>
<item><title>Audio enclosure</title><link>https://example.com/d</link>
<enclosure url="https://cdn.example.com/d.mp3" type="audio/mpeg" length="999"/>
</item>
</channel></rss>"#;
        let feed = parse_feed(xml);
        assert_eq!(feed.entries.len(), 3);
        assert_eq!(
            feed.entries[0].top_image.as_deref(),
            Some("https://cdn.example.com/b.jpg")
        );
        assert_eq!(feed.entries[0].images, vec!["https://cdn.example.com/b.jpg"]);
        // No type attribute: the .png extension still identifies an image.
        assert_eq!(
            feed.entries[1].top_image.as_deref(),
            Some("https://cdn.example.com/c.png")
        );
        // An audio enclosure is media, but not an image.
        assert_eq!(feed.entries[2].top_image, None);
        assert!(feed.entries[2].images.is_empty());
    }

    #[test]
    fn video_media_uses_thumbnail_and_thumbnail_only_item() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/">
<channel><title>Example News</title>
<item><title>Video with thumb</title><link>https://example.com/v</link>
<media:group>
  <media:content url="https://cdn.example.com/v.mp4" type="video/mp4"/>
  <media:thumbnail url="https://cdn.example.com/v-thumb.jpg"/>
</media:group>
</item>
<item><title>Thumbnail only</title><link>https://example.com/t</link>
<media:thumbnail url="https://cdn.example.com/t.jpg"/>
</item>
<item><title>Untyped webp media content</title><link>https://example.com/m</link>
<media:content url="https://cdn.example.com/m.webp"/>
</item>
</channel></rss>"#;
        let feed = parse_feed(xml);
        assert_eq!(feed.entries.len(), 3);
        // The video itself must not become the image; its thumbnail does.
        assert_eq!(
            feed.entries[0].top_image.as_deref(),
            Some("https://cdn.example.com/v-thumb.jpg")
        );
        assert_eq!(feed.entries[0].images, vec!["https://cdn.example.com/v-thumb.jpg"]);
        assert_eq!(
            feed.entries[1].top_image.as_deref(),
            Some("https://cdn.example.com/t.jpg")
        );
        assert_eq!(
            feed.entries[2].top_image.as_deref(),
            Some("https://cdn.example.com/m.webp")
        );
    }

    #[test]
    fn atom_enclosure_link_becomes_top_image() {
        let feed = parse_feed(ATOM_WITH_ENCLOSURE);
        assert_eq!(feed.entries.len(), 1);
        assert_eq!(
            feed.entries[0].top_image.as_deref(),
            Some("https://cdn.example.com/atom.jpg")
        );
        assert_eq!(feed.entries[0].images, vec!["https://cdn.example.com/atom.jpg"]);
        // The article link logic is unchanged by the enclosure link.
        assert_eq!(feed.entries[0].link, "https://example.com/atom1");
    }

    const ATOM_WITH_ENCLOSURE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom Example</title>
  <entry>
    <title>Atom headline</title>
    <link rel="alternate" href="https://example.com/atom1"/>
    <link rel="enclosure" href="https://cdn.example.com/atom.jpg" type="image/jpeg"/>
    <published>2026-08-01T10:00:00Z</published>
    <summary>Short summary</summary>
  </entry>
</feed>"#;

    #[test]
    fn img_in_description_is_fallback_only() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"
  xmlns:media="http://search.yahoo.com/mrss/">
<channel><title>Example News</title>
<item><title>Img in desc</title><link>https://example.com/news/story</link>
<description><![CDATA[<p>Hi</p><img src="https://cdn.example.com/in-desc.jpg" alt="x"/><img src="/rel.jpg" width="1" height="1"/>]]></description>
</item>
<item><title>Relative img in content</title><link>https://example.com/news/story2</link>
<content:encoded><![CDATA[<img src="pic.jpg"/>Body]]></content:encoded>
</item>
<item><title>Structured beats img</title><link>https://example.com/news/story3</link>
<description><![CDATA[<img src="https://cdn.example.com/in-desc.jpg"/>]]></description>
<media:content url="https://cdn.example.com/structured.jpg" type="image/jpeg"/>
</item>
</channel></rss>"#;
        let feed = parse_feed(xml);
        assert_eq!(feed.entries.len(), 3);
        assert_eq!(
            feed.entries[0].top_image.as_deref(),
            Some("https://cdn.example.com/in-desc.jpg")
        );
        // The 1x1 tracking pixel is skipped, so no second image is collected.
        assert_eq!(feed.entries[0].images.len(), 1);
        // Relative src resolved against the article link.
        assert_eq!(
            feed.entries[1].top_image.as_deref(),
            Some("https://example.com/news/pic.jpg")
        );
        // Structured media wins; the body <img> is not appended.
        assert_eq!(
            feed.entries[2].top_image.as_deref(),
            Some("https://cdn.example.com/structured.jpg")
        );
        assert_eq!(feed.entries[2].images, vec!["https://cdn.example.com/structured.jpg"]);
    }

    #[test]
    fn image_fields_normalize_manually_built_entries() {
        let mut entry = FeedEntry {
            top_image: Some("https://a.com/top.jpg".into()),
            ..Default::default()
        };
        let (top, images) = entry.image_fields();
        assert_eq!(top.as_deref(), Some("https://a.com/top.jpg"));
        assert_eq!(images, vec!["https://a.com/top.jpg"]);

        entry.top_image = None;
        entry.images = vec!["https://a.com/only.jpg".into()];
        let (top, images) = entry.image_fields();
        assert_eq!(top.as_deref(), Some("https://a.com/only.jpg"));
        assert_eq!(images, vec!["https://a.com/only.jpg"]);
    }

    #[test]
    fn source_title_attribute_fallback() {
        let xml = r#"<rss><channel><item><title>T</title><link>https://a/x</link>
            <source url="https://a"/></item></channel></rss>"#;
        let feed = parse_feed(xml);
        assert_eq!(feed.entries[0].source, "");
    }
}

//! Additional keyless news/research sources: Hacker News (Algolia), Bluesky
//! public search, arXiv, and PubMed E-utilities.
//!
//! Every source has a pure `parse_*` function (offline-testable) plus a
//! network wrapper over `Client<T: Transport>`.

use serde_json::Value;

use crate::http::{Client, Transport};
use crate::model::Article;
use crate::util::text::strip_tags;
use crate::util::url::quote_plus;

fn string_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn json_or_empty(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// Parse the Algolia Hacker News search response.
pub fn parse_hackernews(body: &str, limit: usize) -> Vec<Article> {
    let value = json_or_empty(body);
    let Some(hits) = value.get("hits").and_then(Value::as_array) else {
        return Vec::new();
    };
    hits.iter()
        .take(limit)
        .filter_map(|hit| {
            let object_id = string_field(hit, "objectID");
            let title = string_field(hit, "title");
            if title.is_empty() {
                return None;
            }
            let url = {
                let link = string_field(hit, "url");
                if link.is_empty() && !object_id.is_empty() {
                    format!("https://news.ycombinator.com/item?id={object_id}")
                } else {
                    link.to_string()
                }
            };
            if url.is_empty() {
                return None;
            }
            let mut article = Article::new(title, url, "Hacker News");
            article.tier = "hackernews".into();
            article.published = string_field(hit, "created_at").to_string();
            let text = strip_tags(string_field(hit, "story_text"));
            article.description = crate::util::text::take_chars(&text, 500);
            let author = string_field(hit, "author");
            if !author.is_empty() {
                article.authors.push(author.to_string());
            }
            Some(article)
        })
        .collect()
}

/// Fetch Hacker News stories via the keyless Algolia API.
pub fn search_hackernews<T: Transport>(
    client: &Client<T>,
    query: &str,
    limit: usize,
) -> Vec<Article> {
    let url = format!(
        "https://hn.algolia.com/api/v1/search?query={}&tags=story&hitsPerPage={limit}",
        quote_plus(query)
    );
    let Ok(response) = client.get(&url) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    parse_hackernews(&response.text(), limit)
}

/// Parse the Bluesky `app.bsky.feed.searchPosts` response.
pub fn parse_bluesky(body: &str, limit: usize) -> Vec<Article> {
    let value = json_or_empty(body);
    let Some(posts) = value.get("posts").and_then(Value::as_array) else {
        return Vec::new();
    };
    posts
        .iter()
        .take(limit)
        .filter_map(|post| {
            let record = post.get("record")?;
            let text = string_field(record, "text");
            if text.trim().is_empty() {
                return None;
            }
            let uri = string_field(post, "uri");
            let rkey = uri.rsplit('/').next().unwrap_or("");
            let author = post.get("author");
            let handle = author.map(|a| string_field(a, "handle")).unwrap_or("");
            let display = author.map(|a| string_field(a, "displayName")).unwrap_or("");
            let url = if !handle.is_empty() && !rkey.is_empty() {
                format!("https://bsky.app/profile/{handle}/post/{rkey}")
            } else {
                uri.to_string()
            };
            if url.is_empty() {
                return None;
            }
            let first_line = text.lines().next().unwrap_or("").trim();
            let title = if first_line.chars().count() > 90 {
                format!("{}…", crate::util::text::take_chars(first_line, 90))
            } else {
                first_line.to_string()
            };
            let mut article = Article::new(
                title,
                url,
                if display.is_empty() { handle } else { display },
            );
            article.tier = "bluesky".into();
            article.published = string_field(record, "createdAt").to_string();
            article.description = crate::util::text::take_chars(text.trim(), 500);
            article.site_name = "Bluesky".into();
            Some(article)
        })
        .collect()
}

/// Fetch posts via the public Bluesky search endpoint.
pub fn search_bluesky<T: Transport>(
    client: &Client<T>,
    query: &str,
    limit: usize,
) -> Vec<Article> {
    let url = format!(
        "https://public.api.bsky.app/xrpc/app.bsky.feed.searchPosts?q={}&limit={limit}",
        quote_plus(query)
    );
    let Ok(response) = client.get(&url) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    parse_bluesky(&response.text(), limit)
}

/// Parse an arXiv Atom feed response.
pub fn parse_arxiv(xml: &str, limit: usize) -> Vec<Article> {
    let feed = crate::feeds::rss::parse_feed(xml);
    feed.entries
        .into_iter()
        .take(limit)
        .filter(|entry| !entry.link.trim().is_empty() && !entry.title.trim().is_empty())
        .map(|entry| {
            let mut article = Article::new(entry.title.trim(), entry.link.trim(), "arXiv");
            article.tier = "arxiv".into();
            article.published = entry.published;
            article.description = crate::util::text::take_chars(
                strip_tags(&entry.description).trim(),
                1000,
            );
            if !entry.author.is_empty() {
                article.authors.push(entry.author);
            }
            article
        })
        .collect()
}

/// Search arXiv papers via the public export API.
pub fn search_arxiv<T: Transport>(
    client: &Client<T>,
    query: &str,
    limit: usize,
) -> Vec<Article> {
    let url = format!(
        "https://export.arxiv.org/api/query?search_query=all:{}&start=0&max_results={limit}&sortBy=submittedDate&sortOrder=descending",
        quote_plus(query)
    );
    let Ok(response) = client.get(&url) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    parse_arxiv(&response.text(), limit)
}

/// Parse PubMed `esearch` JSON into PMIDs.
pub fn parse_pubmed_ids(body: &str) -> Vec<String> {
    let value = json_or_empty(body);
    value
        .pointer("/esearchresult/idlist")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Parse PubMed `esummary` JSON into articles (ordered by `ids`).
pub fn parse_pubmed_summary(body: &str, ids: &[String], limit: usize) -> Vec<Article> {
    let value = json_or_empty(body);
    let Some(result) = value.get("result") else { return Vec::new() };
    ids.iter()
        .take(limit)
        .filter_map(|id| {
            let entry = result.get(id)?;
            let title = strip_tags(string_field(entry, "title")).trim().to_string();
            if title.is_empty() {
                return None;
            }
            let journal = {
                let full = string_field(entry, "fulljournalname");
                if full.is_empty() { string_field(entry, "source") } else { full }
            };
            let url = format!("https://pubmed.ncbi.nlm.nih.gov/{id}/");
            let mut article = Article::new(
                title,
                url,
                if journal.is_empty() { "PubMed" } else { journal },
            );
            article.tier = "pubmed".into();
            article.site_name = "PubMed".into();
            article.published = string_field(entry, "pubdate").to_string();
            if let Some(authors) = entry.get("authors").and_then(Value::as_array) {
                article.authors = authors
                    .iter()
                    .filter_map(|a| {
                        let name = string_field(a, "name");
                        (!name.is_empty()).then(|| name.to_string())
                    })
                    .collect();
            }
            Some(article)
        })
        .collect()
}

/// Search PubMed via two E-utilities calls (esearch then esummary).
pub fn search_pubmed<T: Transport>(
    client: &Client<T>,
    query: &str,
    limit: usize,
) -> Vec<Article> {
    let search_url = format!(
        "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi?db=pubmed&term={}&retmax={limit}&retmode=json",
        quote_plus(query)
    );
    let Ok(response) = client.get(&search_url) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    let ids = parse_pubmed_ids(&response.text());
    if ids.is_empty() {
        return Vec::new();
    }
    let summary_url = format!(
        "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi?db=pubmed&id={}&retmode=json",
        ids.join(",")
    );
    let Ok(response) = client.get(&summary_url) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    parse_pubmed_summary(&response.text(), &ids, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hackernews_hits() {
        let body = r#"{
          "hits": [
            {"objectID": "42", "title": "Rust news engine", "url": "https://example.com/rust",
             "author": "alice", "created_at": "2026-06-01T10:00:00.000Z", "story_text": "<p>Hello</p>"},
            {"objectID": "43", "title": "Ask HN: thread", "url": null,
             "author": "bob", "created_at": "2026-06-02T10:00:00.000Z"}
          ]
        }"#;
        let articles = parse_hackernews(body, 10);
        assert_eq!(articles.len(), 2);
        assert_eq!(articles[0].title, "Rust news engine");
        assert_eq!(articles[0].url, "https://example.com/rust");
        assert_eq!(articles[0].description, "Hello");
        assert_eq!(articles[0].tier, "hackernews");
        assert_eq!(articles[1].url, "https://news.ycombinator.com/item?id=43");
    }

    #[test]
    fn parses_bluesky_posts() {
        let body = r#"{
          "posts": [
            {"uri": "at://did:plc:abc/app.bsky.feed.post/3kxyz",
             "author": {"handle": "alice.bsky.social", "displayName": "Alice"},
             "record": {"text": "Breaking: climate deal reached\nMore details soon",
                        "createdAt": "2026-06-01T10:00:00.000Z"}}
          ]
        }"#;
        let articles = parse_bluesky(body, 10);
        assert_eq!(articles.len(), 1);
        assert_eq!(articles[0].title, "Breaking: climate deal reached");
        assert_eq!(articles[0].source, "Alice");
        assert_eq!(
            articles[0].url,
            "https://bsky.app/profile/alice.bsky.social/post/3kxyz"
        );
        assert_eq!(articles[0].tier, "bluesky");
    }

    #[test]
    fn parses_arxiv_atom() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <feed xmlns="http://www.w3.org/2005/Atom">
          <title>arXiv Query</title>
          <entry>
            <title>News Extraction with Pure Rust</title>
            <id>http://arxiv.org/abs/2606.00001v1</id>
            <updated>2026-06-01T10:00:00Z</updated>
            <summary>A paper about extracting articles in pure Rust.</summary>
            <author><name>Jane Doe</name></author>
          </entry>
        </feed>"#;
        let articles = parse_arxiv(xml, 5);
        assert_eq!(articles.len(), 1);
        assert_eq!(articles[0].title, "News Extraction with Pure Rust");
        assert_eq!(articles[0].url, "http://arxiv.org/abs/2606.00001v1");
        assert_eq!(articles[0].source, "arXiv");
        assert_eq!(articles[0].tier, "arxiv");
    }

    #[test]
    fn parses_pubmed_search_and_summary() {
        let ids = parse_pubmed_ids(r#"{"esearchresult":{"idlist":["111","222"]}}"#);
        assert_eq!(ids, vec!["111".to_string(), "222".to_string()]);
        let summary = r#"{
          "result": {
            "uids": ["111", "222"],
            "111": {"title": "First paper", "fulljournalname": "Journal One",
                    "pubdate": "2026 Jun", "authors": [{"name": "Doe J"}]},
            "222": {"title": "Second paper", "source": "J Two", "pubdate": "2026 Jul"}
          }
        }"#;
        let articles = parse_pubmed_summary(summary, &ids, 5);
        assert_eq!(articles.len(), 2);
        assert_eq!(articles[0].title, "First paper");
        assert_eq!(articles[0].source, "Journal One");
        assert_eq!(articles[0].url, "https://pubmed.ncbi.nlm.nih.gov/111/");
        assert_eq!(articles[1].source, "J Two");
    }
}

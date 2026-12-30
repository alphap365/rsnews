//! Date parsing + ordering helpers — mirrors `processing/ranker.py`.

use crate::rsnews::model::Article;
use crate::rsnews::util::dates;

/// Published unix seconds for an article, if any of its date fields parse.
pub fn article_unix(article: &Article) -> Option<i64> {
    for raw in [&article.published, &article.published_at] {
        if !raw.is_empty() {
            if let Some(dt) = dates::parse_datetime(raw) {
                return Some(dt.unix());
            }
        }
    }
    if let Some(raw) = &article.publish_date {
        if let Some(dt) = dates::parse_datetime(raw) {
            return Some(dt.unix());
        }
    }
    article.published_ts
}

/// Sort by `date` (newest first) | `relevance` (unchanged) | `popularity`
/// (most sources first). Unknown: unchanged.
pub fn sort_articles(articles: Vec<Article>, sort_by: &str) -> Vec<Article> {
    match sort_by {
        "date" => {
            let mut out = articles;
            out.sort_by_key(|a| std::cmp::Reverse(article_unix(a).unwrap_or(i64::MIN)));
            out
        }
        "popularity" => {
            let mut out = articles;
            out.sort_by_key(|a| std::cmp::Reverse(a.sources.len()));
            out
        }
        _ => articles, // "relevance" and unknown: engine order kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(title: &str, published: &str) -> Article {
        let mut a = Article::new(title, "https://x/1", "S");
        a.published = published.into();
        a
    }

    #[test]
    fn sorts_by_date_desc() {
        let out = sort_articles(
            vec![art("old", "Wed, 02 Oct 2002 13:00:00 GMT"), art("new", "2026-08-01T10:00:00Z")],
            "date",
        );
        assert_eq!(out[0].title, "new");
    }

    #[test]
    fn relevance_keeps_order() {
        let out = sort_articles(vec![art("a", ""), art("b", "")], "relevance");
        assert_eq!(out[0].title, "a");
    }
}

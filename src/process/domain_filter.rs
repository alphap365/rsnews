//! Domain allow/deny filtering — mirrors `processing/domain_filter.py`.
//! Whitelist takes precedence when both are given.

use std::collections::HashSet;

use crate::rsnews::model::Article;
use crate::rsnews::util::url::{self, UrlExt as _};

fn normalize_domain(domain: &str) -> String {
    let domain = domain.trim().to_ascii_lowercase();
    let host = if domain.contains("://") {
        url::parse(&domain).map(|u| u.netloc()).unwrap_or(domain.clone())
    } else {
        domain
    };
    host.replace("www.", "").trim_matches('/').to_string()
}

fn article_domain(article: &Article) -> String {
    url::parse(&article.url)
        .map(|u| u.netloc().to_ascii_lowercase().replace("www.", ""))
        .unwrap_or_default()
}

fn domain_matches(article_domain: &str, listed: &str) -> bool {
    article_domain == listed || article_domain.ends_with(&format!(".{listed}"))
}

pub fn filter_by_domain(
    articles: Vec<Article>,
    whitelist: Option<&[String]>,
    blacklist: Option<&[String]>,
) -> Vec<Article> {
    let has_whitelist = whitelist.is_some_and(|w| !w.is_empty());
    let has_blacklist = blacklist.is_some_and(|b| !b.is_empty());
    if !has_whitelist && !has_blacklist {
        return articles;
    }
    if let Some(whitelist) = whitelist.filter(|w| !w.is_empty()) {
        let allowed: HashSet<String> = whitelist.iter().map(|d| normalize_domain(d)).collect();
        return articles
            .into_iter()
            .filter(|a| {
                let dom = article_domain(a);
                allowed.iter().any(|listed| domain_matches(&dom, listed))
            })
            .collect();
    }
    let blocked: HashSet<String> =
        blacklist.unwrap_or(&[]).iter().map(|d| normalize_domain(d)).collect();
    articles
        .into_iter()
        .filter(|a| {
            let dom = article_domain(a);
            !blocked.iter().any(|listed| domain_matches(&dom, listed))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(url: &str) -> Article {
        Article::new("T", url, "S")
    }

    #[test]
    fn whitelist_wins_and_matches_subdomains() {
        let arts = vec![
            art("https://www.bbc.com/news/1"),
            art("https://news.bbc.com/2"),
            art("https://cnn.com/3"),
        ];
        let kept = filter_by_domain(arts, Some(&["bbc.com".into()]), Some(&["cnn.com".into()]));
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn blacklist_drops_matches() {
        let arts = vec![art("https://a.com/1"), art("https://spam.example.com/2")];
        let kept = filter_by_domain(arts, None, Some(&["spam.example.com".into()]));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].url, "https://a.com/1");
    }

    #[test]
    fn passthrough_without_lists() {
        let arts = vec![art("https://a.com/1")];
        assert_eq!(filter_by_domain(arts.clone(), None, None).len(), 1);
    }
}

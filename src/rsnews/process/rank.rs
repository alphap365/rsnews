//! Relevance ranking: BM25 (own Okapi implementation) > TF-IDF > term
//! frequency — mirrors `processing/rank.py`, including its TF-IDF formula
//! and fallbacks. Every method writes `rank_score` and re-sorts desc.

use std::collections::{HashMap, HashSet};

use crate::rsnews::model::Article;
use crate::rsnews::util::text::{self, nfc};

const DEFAULT_SEARCH_IN: &[&str] = &["title", "description", "text"];

fn article_text(article: &Article, search_in: &[String]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for field in search_in {
        let value = match field.as_str() {
            "title" => &article.title,
            "description" => &article.description,
            "body" | "text" => &article.text,
            _ => continue,
        };
        if !value.is_empty() {
            parts.push(value);
        }
    }
    nfc(&parts.join(" "))
}

fn tokenize(text: &str) -> Vec<String> {
    text::tokenize(text)
}

fn score_basic(texts: &[String], query_tokens: &[String]) -> Vec<f64> {
    if query_tokens.is_empty() {
        return vec![0.0; texts.len()];
    }
    let qset: HashSet<&str> = query_tokens.iter().map(|s| s.as_str()).collect();
    texts
        .iter()
        .map(|text| {
            tokenize(text).iter().filter(|t| qset.contains(t.as_str())).count() as f64
        })
        .collect()
}

fn score_tfidf(texts: &[String], query_tokens: &[String]) -> Vec<f64> {
    let n = texts.len();
    if n == 0 || query_tokens.is_empty() {
        return vec![0.0; n];
    }
    let tokenized: Vec<Vec<String>> = texts.iter().map(|t| tokenize(t)).collect();
    let mut df: HashMap<&str, usize> = HashMap::new();
    for toks in &tokenized {
        let unique: HashSet<&str> = toks.iter().map(|s| s.as_str()).collect();
        for term in unique {
            *df.entry(term).or_insert(0) += 1;
        }
    }
    let qset: HashSet<&str> = query_tokens.iter().map(|s| s.as_str()).collect();
    tokenized
        .iter()
        .map(|toks| {
            if toks.is_empty() {
                return 0.0;
            }
            let mut tf: HashMap<&str, usize> = HashMap::new();
            for tok in toks {
                *tf.entry(tok.as_str()).or_insert(0) += 1;
            }
            let total = toks.len() as f64;
            let mut score = 0.0;
            for q in &qset {
                if let Some(count) = tf.get(q) {
                    let idf = ((1 + n) as f64 / (1 + df.get(q).copied().unwrap_or(0)) as f64).ln() + 1.0;
                    score += (*count as f64 / total) * idf;
                }
            }
            score
        })
        .collect()
}

/// Okapi BM25 (k1=1.5, b=0.75), the same defaults bm25s uses.
fn score_bm25(texts: &[String], query_tokens: &[String]) -> Vec<f64> {
    let n = texts.len();
    if n == 0 || query_tokens.is_empty() {
        return vec![0.0; n];
    }
    const K1: f64 = 1.5;
    const B: f64 = 0.75;
    let tokenized: Vec<Vec<String>> = texts.iter().map(|t| tokenize(t)).collect();
    if !tokenized.iter().any(|t| !t.is_empty()) {
        return vec![0.0; n];
    }
    let avgdl = tokenized.iter().map(|t| t.len() as f64).sum::<f64>() / n as f64;
    let mut df: HashMap<&str, usize> = HashMap::new();
    for toks in &tokenized {
        let unique: HashSet<&str> = toks.iter().map(|s| s.as_str()).collect();
        for term in unique {
            *df.entry(term).or_insert(0) += 1;
        }
    }
    let qset: HashSet<&str> = query_tokens.iter().map(|s| s.as_str()).collect();
    tokenized
        .iter()
        .map(|toks| {
            if toks.is_empty() || avgdl == 0.0 {
                return 0.0;
            }
            let mut tf: HashMap<&str, usize> = HashMap::new();
            for tok in toks {
                *tf.entry(tok.as_str()).or_insert(0) += 1;
            }
            let dl = toks.len() as f64;
            let mut score = 0.0;
            for q in &qset {
                if let Some(count) = tf.get(q) {
                    let df_q = *df.get(q).unwrap_or(&0) as f64;
                    let idf = ((n as f64 - df_q + 0.5) / (df_q + 0.5) + 1.0).ln();
                    let tf_norm = (*count as f64) * (K1 + 1.0)
                        / (*count as f64 + K1 * (1.0 - B + B * dl / avgdl));
                    score += idf * tf_norm;
                }
            }
            score
        })
        .collect()
}

/// Rank by relevance to `query`. `method`: auto|bm25|tfidf|basic.
/// Blank query: scores set to 0.0, order preserved.
pub fn rank_articles(
    mut articles: Vec<Article>,
    query: Option<&str>,
    method: &str,
    search_in: Option<&[String]>,
    top_k: Option<usize>,
) -> Vec<Article> {
    if articles.is_empty() {
        return articles;
    }
    let method = if ["auto", "bm25", "tfidf", "basic"].contains(&method) { method } else { "auto" };
    let Some(query) = query.filter(|q| !q.trim().is_empty()) else {
        for article in &mut articles {
            if article.rank_score.is_none() {
                article.rank_score = Some(0.0);
            }
        }
        if let Some(k) = top_k {
            articles.truncate(k);
        }
        return articles;
    };

    let fields_owned: Vec<String> = DEFAULT_SEARCH_IN.iter().map(|s| s.to_string()).collect();
    let fields: &[String] = search_in.unwrap_or(&fields_owned);
    let texts: Vec<String> = articles.iter().map(|a| article_text(a, fields)).collect();
    let q_tokens = tokenize(query);

    let scores = match method {
        "basic" => score_basic(&texts, &q_tokens),
        "tfidf" => score_tfidf(&texts, &q_tokens),
        _ => {
            // auto/bm25: own BM25 always available; empty-token edge -> tfidf
            if q_tokens.is_empty() || !texts.iter().any(|t| !tokenize(t).is_empty()) {
                score_tfidf(&texts, &q_tokens)
            } else {
                score_bm25(&texts, &q_tokens)
            }
        }
    };
    for (article, score) in articles.iter_mut().zip(scores) {
        article.rank_score = Some(score);
    }
    articles.sort_by(|a, b| {
        b.rank_score.unwrap_or(0.0).partial_cmp(&a.rank_score.unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)
    });
    if let Some(k) = top_k {
        articles.truncate(k);
    }
    articles
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(title: &str, desc: &str) -> Article {
        let mut a = Article::new(title, "https://x/1", "S");
        a.description = desc.into();
        a
    }

    #[test]
    fn bm25_ranks_relevant_first() {
        let arts = vec![
            art("Cooking recipes for dinner", "how to cook pasta at home tonight"),
            art("Climate summit reaches agreement", "world leaders agreed on climate action today"),
            art("Local sports roundup", "the home team won the match last night"),
        ];
        let out = rank_articles(arts, Some("climate agreement leaders"), "auto", None, None);
        assert_eq!(out[0].title, "Climate summit reaches agreement");
        assert!(out[0].rank_score.unwrap() > 0.0);
    }

    #[test]
    fn tfidf_and_basic_work() {
        let arts = vec![art("cats and dogs", ""), art("quantum physics", "")];
        let out = rank_articles(arts.clone(), Some("cats"), "tfidf", None, None);
        assert_eq!(out[0].title, "cats and dogs");
        let out = rank_articles(arts, Some("quantum"), "basic", None, Some(1));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "quantum physics");
    }

    #[test]
    fn blank_query_preserves_order() {
        let arts = vec![art("first", ""), art("second", "")];
        let out = rank_articles(arts, Some("  "), "auto", None, None);
        assert_eq!(out[0].title, "first");
        assert_eq!(out[0].rank_score, Some(0.0));
    }
}

//! Extractive summarization (frequency fallback) — mirrors
//! `processing/summarizer.py` without the optional sumy/LSA backend.
//! Python tries sumy LSA first and falls back to exactly this algorithm;
//! we ship only the fallback (documented divergence, Phase 5 may revisit
//! LSA via nalgebra if parity demands it).

use std::collections::{HashMap, HashSet};

use crate::model::Article;
use crate::util::text::{normalize_title, split_sentences};

const FALLBACK_STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "in", "on", "at", "to", "for", "of", "with", "is",
    "are", "was", "were", "be", "been", "that", "this", "it", "from", "as", "by", "if", "not",
    "you", "we", "they", "he", "she",
];

const KEYWORD_STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "in", "on", "at", "to", "for", "of", "with", "is",
    "are", "was", "were", "be", "been", "that", "this", "it", "from", "as", "by", "if", "not",
    "you", "we", "they", "he",
];

#[derive(Clone, Debug, PartialEq)]
pub struct SummaryWithKeywords {
    pub summary: String,
    pub keywords: Vec<String>,
    pub coverage: f64,
}

/// Lowercased ASCII word runs of length >= 2 (`\b[a-z]{2,}\b` on lowered text).
fn ascii_words(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut words = Vec::new();
    let mut current = String::new();
    for c in lower.chars() {
        if c.is_ascii_alphabetic() {
            current.push(c);
        } else {
            if current.chars().count() >= 2 {
                words.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.chars().count() >= 2 {
        words.push(current);
    }
    words
}

fn summarize_fallback(text: &str, sentence_count: usize) -> String {
    if text.trim().is_empty() || text.trim().chars().count() < 100 {
        return text.chars().take(300).collect();
    }
    let sentences: Vec<String> = split_sentences(text.trim())
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if sentences.len() <= sentence_count {
        return sentences.join(" ");
    }
    let stopwords: HashSet<&str> = FALLBACK_STOPWORDS.iter().copied().collect();
    let mut word_freq: HashMap<String, usize> = HashMap::new();
    for word in ascii_words(text) {
        if !stopwords.contains(word.as_str()) && word.chars().count() > 3 {
            *word_freq.entry(word).or_insert(0) += 1;
        }
    }
    if word_freq.is_empty() {
        return sentences.iter().take(sentence_count).cloned().collect::<Vec<_>>().join(" ");
    }
    let max_freq = *word_freq.values().max().unwrap_or(&1) as f64;
    let mut scored: Vec<(usize, f64, String)> = sentences
        .into_iter()
        .enumerate()
        .map(|(idx, sentence)| {
            let score: f64 = ascii_words(&sentence)
                .iter()
                .filter_map(|w| word_freq.get(w).map(|count| *count as f64 / max_freq))
                .sum();
            (idx, score, sentence)
        })
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut top: Vec<(usize, String)> =
        scored.into_iter().take(sentence_count).map(|(i, _, s)| (i, s)).collect();
    top.sort_by_key(|(i, _)| *i);
    top.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join(" ")
}

pub fn summarize_text(text: &str, sentence_count: usize) -> String {
    if text.trim().chars().count() < 100 {
        return text.chars().take(300).collect();
    }
    summarize_fallback(text, sentence_count)
}

pub fn summarize_with_keywords(
    text: &str,
    sentence_count: usize,
    top_words: usize,
) -> SummaryWithKeywords {
    let summary = summarize_text(text, sentence_count);
    let stopwords: HashSet<&str> = KEYWORD_STOPWORDS.iter().copied().collect();
    let mut word_freq: HashMap<String, usize> = HashMap::new();
    for word in ascii_words(text) {
        if !stopwords.contains(word.as_str()) && word.chars().count() > 4 {
            *word_freq.entry(word).or_insert(0) += 1;
        }
    }
    let mut ranked: Vec<(&String, &usize)> = word_freq.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let keywords: Vec<String> =
        ranked.iter().take(top_words).map(|(word, _)| (*word).clone()).collect();
    let coverage = if text.is_empty() {
        0.0
    } else {
        summary.chars().count() as f64 / text.chars().count() as f64
    };
    // Python rounds coverage to 3 decimals; keep full precision here
    // (tests compare approximately).
    SummaryWithKeywords { summary, keywords, coverage }
}

/// Multi-document summary result across a story cluster.
#[derive(Clone, Debug, PartialEq)]
pub struct ClusterSummary {
    pub summary: String,
    pub keywords: Vec<String>,
    pub source_count: usize,
    pub coverage: f64,
}

/// Multi-document extractive summary over a cluster of articles. Candidate
/// sentences from each article body/description are scored by corpus term
/// frequency plus cross-source agreement, then selected with a
/// Maximal-Marginal-Relevance style redundancy penalty.
pub fn summarize_articles(articles: &[Article], sentence_count: usize) -> ClusterSummary {
    let docs: Vec<&Article> = articles.iter().filter(|a| !a.body().trim().is_empty()).collect();
    if docs.is_empty() {
        return ClusterSummary {
            summary: String::new(),
            keywords: Vec::new(),
            source_count: 0,
            coverage: 0.0,
        };
    }
    let all_text: String = docs
        .iter()
        .map(|a| format!("{} {}", a.title, a.body()))
        .collect::<Vec<_>>()
        .join(" ");
    let stopwords: HashSet<&str> = FALLBACK_STOPWORDS.iter().copied().collect();
    let mut word_freq: HashMap<String, usize> = HashMap::new();
    for word in ascii_words(&all_text) {
        if !stopwords.contains(word.as_str()) && word.chars().count() > 3 {
            *word_freq.entry(word).or_insert(0) += 1;
        }
    }
    let max_freq = *word_freq.values().max().unwrap_or(&1) as f64;

    struct Candidate {
        doc_index: usize,
        sentence_index: usize,
        text: String,
        score: f64,
        words: HashSet<String>,
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (doc_index, article) in docs.iter().enumerate() {
        for (sentence_index, sentence) in split_sentences(article.body()).into_iter().enumerate() {
            let sentence = sentence.trim().to_string();
            let key = normalize_title(&sentence);
            if key.is_empty() {
                continue;
            }
            if let Some(&existing) = seen.get(&key) {
                // Same sentence carried by another outlet: boost its rank.
                candidates[existing].score *= 1.35;
                continue;
            }
            let words: Vec<String> = ascii_words(&sentence);
            let word_set: HashSet<String> = words.iter().cloned().collect();
            let score: f64 = words
                .iter()
                .filter_map(|w| word_freq.get(w).map(|n| *n as f64 / max_freq))
                .sum();
            seen.insert(key, candidates.len());
            candidates.push(Candidate {
                doc_index,
                sentence_index,
                text: sentence,
                score,
                words: word_set,
            });
        }
    }
    if candidates.is_empty() {
        return ClusterSummary {
            summary: String::new(),
            keywords: Vec::new(),
            source_count: docs.len(),
            coverage: 0.0,
        };
    }

    let mut selected: Vec<usize> = Vec::new();
    while selected.len() < sentence_count.max(1) && selected.len() < candidates.len() {
        let mut best: Option<(usize, f64)> = None;
        for (idx, candidate) in candidates.iter().enumerate() {
            if selected.contains(&idx) {
                continue;
            }
            let overlap: f64 = selected
                .iter()
                .map(|&s| {
                    let other = &candidates[s].words;
                    if candidate.words.is_empty() || other.is_empty() {
                        0.0
                    } else {
                        candidate.words.intersection(other).count() as f64
                            / candidate.words.union(other).count() as f64
                    }
                })
                .fold(0.0, f64::max);
            let mmr = candidate.score - 0.5 * overlap;
            if best.is_none_or(|(_, score)| mmr > score) {
                best = Some((idx, mmr));
            }
        }
        let Some((idx, _)) = best else { break };
        selected.push(idx);
    }
    selected.sort_by_key(|&i| (candidates[i].doc_index, candidates[i].sentence_index));
    let summary = selected
        .iter()
        .map(|&i| candidates[i].text.as_str())
        .collect::<Vec<_>>()
        .join(" ");

    let mut ranked: Vec<(&String, &usize)> = word_freq.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let keywords = ranked.iter().take(5).map(|(w, _)| (*w).clone()).collect();
    let total_chars: usize = docs.iter().map(|a| a.body().chars().count()).sum();
    let coverage = if total_chars == 0 {
        0.0
    } else {
        (summary.chars().count() as f64 / total_chars as f64).min(1.0)
    };
    ClusterSummary {
        summary,
        keywords,
        source_count: docs.len(),
        coverage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "The city council approved the annual budget on Tuesday after a long debate. \
        Officials said the budget will fund schools, roads, and hospitals across the district this year. \
        The mayor praised the budget as a milestone for the city and its residents everywhere. \
        Critics warned the budget leaves little room for emergencies during the coming winter months. \
        Residents welcomed the budget announcement at a packed town hall meeting on Tuesday evening.";

    #[test]
    fn short_text_truncates() {
        assert_eq!(summarize_text("hello world", 3), "hello world");
    }

    #[test]
    fn picks_top_sentences_in_order() {
        let summary = summarize_text(TEXT, 2);
        let sentences = split_sentences(TEXT);
        let picked: Vec<&str> = sentences.iter().filter(|s| summary.contains(s.trim())).map(|s| s.trim()).collect();
        assert_eq!(picked.len(), 2);
        assert!(summary.contains("budget"));
    }

    #[test]
    fn keywords_extracted() {
        let result = summarize_with_keywords(TEXT, 2, 3);
        assert_eq!(result.keywords.len(), 3);
        assert!(result.keywords.iter().all(|k| k.chars().count() > 4));
        assert!(result.coverage > 0.0 && result.coverage <= 1.0);
    }

    #[test]
    fn multi_document_summary_combines_sources() {
        let mut a = Article::new("Budget approved", "https://a/1", "A");
        a.text = "The city council approved the annual budget on Tuesday after a long debate. \
            Officials said the budget will fund schools and roads across the district."
            .into();
        let mut b = Article::new("Budget passes council", "https://b/2", "B");
        b.text = "The city council approved the annual budget on Tuesday after a long debate. \
            The mayor praised the budget as a milestone for residents."
            .into();
        let summary = summarize_articles(&[a, b], 2);
        assert_eq!(summary.source_count, 2);
        assert!(!summary.summary.is_empty());
        assert!(!summary.keywords.is_empty());
        assert!(summary.coverage > 0.0 && summary.coverage <= 1.0);
        // Duplicate sentence across outlets must appear only once.
        assert_eq!(summary.summary.matches("approved the annual budget").count(), 1);
    }
}

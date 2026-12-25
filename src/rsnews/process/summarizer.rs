//! Extractive summarization (frequency fallback) — mirrors
//! `processing/summarizer.py` without the optional sumy/LSA backend.
//! Python tries sumy LSA first and falls back to exactly this algorithm;
//! we ship only the fallback (documented divergence, Phase 5 may revisit
//! LSA via nalgebra if parity demands it).

use std::collections::{HashMap, HashSet};

use crate::rsnews::util::text::split_sentences;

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
}

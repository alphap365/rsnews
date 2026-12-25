//! Query/topic/exclusion token filtering — mirrors `processing/token_filter.py`.
//!
//! Word-boundary matching: a term matches as a whole token (lookaround
//! semantics ported via `fancy-regex` search + manual boundary checks,
//! since the regex crate has no lookaround). Hyphenated terms also match
//! their spaced variant ("covid-19" ~ "covid 19"); CJK edges skip the
//! boundary check on that side. Missing fields never penalize an article.

use crate::rsnews::model::Article;
use crate::rsnews::util::text::{is_word_char, nfc};

const HYPHENS: &[char] = &['-', '\u{2010}', '\u{2011}', '\u{2012}', '\u{2013}', '\u{2014}', '\u{2015}'];
const EDGE_PUNCT: &[char] = &[',', '.', ';', ':', '!', '?', '(', ')', '[', ']', '{', '}', '"', '\''];

#[derive(Clone, Debug, Default)]
pub struct FilterOptions {
    pub query: Option<String>,
    pub query_mode: String, // "any" (default when empty) | "all" | "exact_phrase"
    pub exclude_terms: Option<Vec<String>>,
    pub search_in: Option<Vec<String>>,
    pub topic: Option<Vec<String>>,
    pub topic_mode: String,
}

impl FilterOptions {
    pub fn mode(&self) -> &str {
        if self.query_mode.is_empty() { "any" } else { &self.query_mode }
    }
    pub fn topic_mode_str(&self) -> &str {
        if self.topic_mode.is_empty() { "any" } else { &self.topic_mode }
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ac00}'..='\u{d7af}')
}

/// Split a query into terms: `"quoted phrases"` kept whole, bare
/// whitespace tokens trimmed of edge punctuation.
pub fn query_terms(query: &str) -> Vec<String> {
    let query = nfc(query);
    let mut terms = Vec::new();
    let mut chars = query.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            let mut phrase = String::new();
            for next in chars.by_ref() {
                if next == '"' {
                    break;
                }
                phrase.push(next);
            }
            let phrase = phrase.trim().to_string();
            if !phrase.is_empty() {
                terms.push(phrase);
            }
        } else if c.is_whitespace() {
            continue;
        } else {
            let mut bare = String::new();
            bare.push(c);
            for next in chars.by_ref() {
                if next.is_whitespace() {
                    break;
                }
                bare.push(next);
            }
            let term = bare.trim_matches(|ch| EDGE_PUNCT.contains(&ch)).trim().to_string();
            if !term.is_empty() {
                terms.push(term);
            }
        }
    }
    terms
}

fn escape_term(term: &str) -> String {
    let mut out = String::new();
    for c in term.chars() {
        if c == ' ' {
            out.push_str(r"\s+");
        } else if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
            out.push(c);
        } else {
            out.push(c);
        }
    }
    out
}

/// True when `term` occurs in `text` as a whole token (see module docs).
pub fn term_matches(text: &str, term: &str) -> bool {
    if term.is_empty() {
        return false;
    }
    let spaced: String = term
        .split(|c| HYPHENS.contains(&c))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut variants = vec![escape_term(term)];
    if spaced != term && !spaced.is_empty() {
        variants.push(escape_term(&spaced));
    }
    variants.sort_by(|a, b| b.len().cmp(&a.len()));
    variants.dedup();
    let pattern = format!("(?i){}", variants.join("|"));
    let Ok(re) = fancy_regex::Regex::new(&pattern) else {
        return false;
    };
    let first_char = term.chars().next();
    let last_char = term.chars().last();
    for mat in re.find_iter(text) {
        let Ok(m) = mat else { continue };
        let (start, end) = (m.start(), m.end());
        let left_ok = first_char.is_some_and(is_cjk)
            || text[..start].chars().next_back().is_none_or(|c| !is_word_char(c));
        let right_ok = last_char.is_some_and(is_cjk)
            || text[end..].chars().next().is_none_or(|c| !is_word_char(c));
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

fn field_text(article: &Article, search_in: &[String]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if search_in.iter().any(|f| f == "title") && !article.title.is_empty() {
        parts.push(&article.title);
    }
    if search_in.iter().any(|f| f == "description") && !article.description.is_empty() {
        parts.push(&article.description);
    }
    if search_in.iter().any(|f| f == "body") && !article.text.is_empty() {
        parts.push(&article.text);
    }
    nfc(&parts.join(" "))
}

fn combine_hits(text: &str, terms: &[String], mode: &str) -> bool {
    if mode == "all" {
        terms.iter().all(|t| term_matches(text, t))
    } else {
        terms.iter().any(|t| term_matches(text, t))
    }
}

fn matches_query(article: &Article, query: &str, query_mode: &str, search_in: &[String]) -> bool {
    let text = field_text(article, search_in);
    if text.trim().is_empty() {
        return true; // nothing to check against; don't punish missing fields
    }
    if query_mode == "exact_phrase" {
        let phrase = nfc(query).trim().trim_matches('"').trim().to_string();
        return phrase.is_empty() || term_matches(&text, &phrase);
    }
    let terms = query_terms(query);
    if terms.is_empty() {
        return true;
    }
    combine_hits(&text, &terms, query_mode)
}

fn excludes_terms(article: &Article, exclude_terms: Option<&[String]>, search_in: &[String]) -> bool {
    let Some(exclude_terms) = exclude_terms.filter(|terms| !terms.is_empty()) else {
        return true;
    };
    let text = field_text(article, search_in);
    if text.trim().is_empty() {
        return true;
    }
    for term in exclude_terms {
        let term = nfc(term).trim().trim_matches('"').trim().to_string();
        if !term.is_empty() && term_matches(&text, &term) {
            return false;
        }
    }
    true
}

fn topic_text(article: &Article) -> String {
    let mut parts: Vec<&str> = vec![
        &article.title,
        &article.description,
        &article.text,
        &article.category,
    ];
    for kw in &article.keywords {
        parts.push(kw);
    }
    nfc(&parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" "))
}

/// Split a topic string on commas into terms (list input passes through).
pub fn topic_terms(topic: &str) -> Vec<String> {
    if topic.contains(',') {
        topic.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
    } else if topic.trim().is_empty() {
        Vec::new()
    } else {
        vec![topic.trim().to_string()]
    }
}

fn matches_topic(article: &Article, terms: &[String], topic_mode: &str) -> bool {
    if terms.is_empty() {
        return true;
    }
    let text = topic_text(article);
    if text.trim().is_empty() {
        return true;
    }
    if topic_mode == "exact_phrase" {
        let phrase = nfc(&terms.join(" ")).trim().to_string();
        return phrase.is_empty() || term_matches(&text, &phrase);
    }
    combine_hits(&text, terms, topic_mode)
}

/// Apply query + exclude_terms + topic filtering (independent, ANDed).
pub fn filter_articles(articles: Vec<Article>, options: &FilterOptions) -> Vec<Article> {
    let search_in_owned: Vec<String> = vec!["title".into(), "description".into()];
    let search_in: &[String] = options.search_in.as_deref().unwrap_or(&search_in_owned);
    articles
        .into_iter()
        .filter(|art| {
            if let Some(query) = &options.query {
                if !query.is_empty() && !matches_query(art, query, options.mode(), search_in) {
                    return false;
                }
            }
            if !excludes_terms(art, options.exclude_terms.as_deref(), search_in) {
                return false;
            }
            if let Some(topic) = &options.topic {
                if !topic.is_empty() && !matches_topic(art, topic, options.topic_mode_str()) {
                    return false;
                }
            }
            true
        })
        .collect()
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
    fn query_terms_keep_quoted_phrases() {
        assert_eq!(query_terms(r#"climate "green energy" policy,"#), vec!["climate", "green energy", "policy"]);
    }

    #[test]
    fn word_boundary_matching() {
        assert!(term_matches("The cat sat", "cat"));
        assert!(!term_matches("concatenate strings", "cat"));
        // Python semantics: hyphenated term also matches spaced text.
        assert!(term_matches("covid 19 cases", "covid-19"));
        assert!(term_matches("Price of $AAPL today", "$AAPL"));
    }

    #[test]
    fn filter_modes() {
        let arts = vec![
            art("Climate summit opens", "world leaders meet"),
            art("Markets rally", "stocks climb"),
        ];
        let any = FilterOptions { query: Some("climate".into()), ..Default::default() };
        assert_eq!(filter_articles(arts.clone(), &any).len(), 1);
        let all = FilterOptions {
            query: Some("climate markets".into()),
            query_mode: "all".into(),
            ..Default::default()
        };
        assert_eq!(filter_articles(arts.clone(), &all).len(), 0);
        let exclude = FilterOptions {
            query: Some("summit".into()),
            exclude_terms: Some(vec!["climate".into()]),
            ..Default::default()
        };
        assert_eq!(filter_articles(arts, &exclude).len(), 0);
    }

    #[test]
    fn missing_fields_are_not_punished() {
        let arts = vec![art("", "")];
        let opts = FilterOptions { query: Some("anything".into()), ..Default::default() };
        assert_eq!(filter_articles(arts, &opts).len(), 1);
    }
}

//! Unicode-aware text helpers shared by filters, dedupe and ranking.
//!
//! `normalize_title` is the clustering key: it must stay byte-identical to
//! the Python implementation, because cluster thresholds (0.72-0.75) were
//! tuned against it.

/// NFC normalization (`unicodedata.normalize("NFC", s)` in Python).
pub fn nfc(input: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    input.nfc().collect()
}

/// Combining marks (Unicode categories Mn/Mc/Me).
pub fn is_combining_mark(c: char) -> bool {
    use unicode_categories::UnicodeCategories as _;
    // Unicode general categories Mn / Mc / Me (the `M` classes), matching
    // Python `unicodedata.category(ch).startswith("M")` exactly.
    c.is_mark()
}

/// Word characters: alphanumeric, underscore, or combining mark.
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || is_combining_mark(c)
}

/// Collapse runs of whitespace to a single space and trim.
pub fn collapse_ws(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Clustering/dedupe key. Equivalent to `textutil.normalize_title`.
pub fn normalize_title(title: &str) -> String {
    let lowered = nfc(title).to_lowercase();
    let mut out = String::with_capacity(lowered.len());
    for ch in lowered.chars() {
        if ch.is_whitespace() {
            out.push(' ');
        } else if is_word_char(ch) {
            out.push(ch);
        }
    }
    collapse_ws(&out)
}

/// Lowercased word tokens longer than one character. Mirrors `rank._tokenize`.
pub fn tokenize(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in input.chars() {
        if is_word_char(ch) {
            current.push(ch);
        } else if !current.is_empty() {
            if current.chars().count() > 1 {
                tokens.push(current.to_lowercase());
            }
            current.clear();
        }
    }
    if !current.is_empty() && current.chars().count() > 1 {
        tokens.push(current.to_lowercase());
    }
    tokens
}

/// Split on sentence terminators followed by whitespace, like
/// `re.split(r"(?<=[.!?])\s+")`.
pub fn split_sentences(input: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?') {
            let mut lookahead = chars.clone();
            if lookahead.next().is_some_and(char::is_whitespace) {
                let trimmed = current.trim();
                if !trimmed.is_empty() {
                    sentences.push(trimmed.to_string());
                }
                current.clear();
            }
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        sentences.push(trimmed.to_string());
    }
    sentences
}

/// Remove tags and decode the handful of entities that appear in feed
/// descriptions. Not a general HTML cleaner — the `html` module handles that.
pub fn strip_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_basic_entities(&out)
}

pub fn decode_basic_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        let tail = &rest[idx..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        if end > 12 {
            out.push('&');
            rest = &tail[1..];
            continue;
        }
        let entity = &tail[1..end];
        let replacement = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            "hellip" => Some('…'),
            "rsquo" => Some('’'),
            "lsquo" => Some('‘'),
            "ldquo" => Some('“'),
            "rdquo" => Some('”'),
            _ => {
                if let Some(num) = entity.strip_prefix('#') {
                    let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        num.parse::<u32>().ok()
                    };
                    code.and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        match replacement {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Truncate on a character boundary, appending an ellipsis when cut.
pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let mut out: String = input.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Byte-safe prefix truncation without an ellipsis (Python's `[:500]`).
pub fn take_chars(input: &str, max_chars: usize) -> String {
    input.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_title_matches_python() {
        assert_eq!(normalize_title("  Hello, World!  "), "hello world");
        assert_eq!(normalize_title("A-B_C"), "ab_c");
        assert_eq!(normalize_title("Café — Naïve"), "café naïve");
        assert_eq!(normalize_title("  multiple   spaces "), "multiple spaces");
        assert_eq!(normalize_title("हिन्दी समाचार"), "हिन्दी समाचार");
        assert_eq!(normalize_title(""), "");
    }

    #[test]
    fn tokenize_filters_single_chars_and_lowercases() {
        assert_eq!(tokenize("The quick, brown FOX!"), vec!["the", "quick", "brown", "fox"]);
        assert_eq!(tokenize("a bb c"), vec!["bb"]);
        assert!(tokenize("!?- ").is_empty());
    }

    #[test]
    fn sentence_splitting() {
        let s = split_sentences("One. Two! Three? Four");
        assert_eq!(s, vec!["One.", "Two!", "Three?", "Four"]);
        assert_eq!(split_sentences("No terminator"), vec!["No terminator"]);
        assert_eq!(split_sentences("3.14 is pi"), vec!["3.14 is pi"]);
    }

    #[test]
    fn strip_tags_removes_markup() {
        assert_eq!(strip_tags("<p>Hello <b>world</b></p>"), "Hello world");
        assert_eq!(strip_tags("a &amp; b &lt;c&gt;"), "a & b <c>");
        assert_eq!(strip_tags("&#8212; &#x41;"), "— A");
    }

    #[test]
    fn unknown_entities_are_preserved() {
        assert_eq!(decode_basic_entities("&notreal; &amp;"), "&notreal; &");
        assert_eq!(decode_basic_entities("100% & rising"), "100% & rising");
    }

    #[test]
    fn truncation_is_char_safe() {
        assert_eq!(truncate_chars("héllo", 3), "hél…");
        assert_eq!(truncate_chars("hi", 5), "hi");
        assert_eq!(take_chars("héllo", 3), "hél");
    }

    #[test]
    fn combining_marks_are_kept() {
        assert!(is_combining_mark('\u{0301}')); // combining acute
        assert!(!is_combining_mark('a'));
        // NFC composes e + combining acute into é, as Python does.
        assert_eq!(normalize_title("e\u{0301}"), "\u{00e9}");
        assert_eq!(nfc("e\u{0301}"), "\u{00e9}");
    }
}

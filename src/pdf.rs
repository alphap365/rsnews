//! PDF text extraction support.
//!
//! Uses the pure-Rust `pdf-extract` crate when the `pdf` feature is enabled.
//! Without the feature the function returns `Error::Unsupported` so callers
//! can degrade gracefully.

use crate::error::{Error, Result};

/// Extract plain text from PDF bytes.
pub fn extract_text(bytes: &[u8]) -> Result<String> {
    #[cfg(feature = "pdf")]
    {
        let text = pdf_extract::extract_text_from_mem(bytes)
            .map_err(|e| Error::Parse(format!("pdf extraction failed: {e}")))?;
        Ok(normalize_pdf_text(&text))
    }
    #[cfg(not(feature = "pdf"))]
    {
        let _ = bytes;
        Err(Error::Unsupported(
            "pdf support is not built in; rebuild with `--features pdf`".into(),
        ))
    }
}

/// Collapse PDF extraction artifacts (form-feed page breaks, ragged spaces).
pub fn normalize_pdf_text(raw: &str) -> String {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in raw.replace('\u{000c}', "\n\n").lines() {
        let trimmed = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if trimmed.is_empty() {
            if !current.trim().is_empty() {
                paragraphs.push(current.trim().to_string());
            }
            current.clear();
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(&trimmed);
        }
    }
    if !current.trim().is_empty() {
        paragraphs.push(current.trim().to_string());
    }
    paragraphs.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::normalize_pdf_text;

    #[test]
    fn normalizes_pdf_whitespace_and_page_breaks() {
        let raw = "Title line   with spaces\nsecond line\u{000c}Page two text\n\n\nNext para";
        let out = normalize_pdf_text(raw);
        assert_eq!(out, "Title line with spaces second line\n\nPage two text\n\nNext para");
    }
}

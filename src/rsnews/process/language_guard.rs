//! Language filtering via `whatlang` — mirrors `processing/language_guard.py`
//! (same supported-code set and alias groups; whatlang covers most of them).
//!
//! Undetectable articles (too short / ambiguous) are kept rather than
//! penalized for a guard limitation. Unsupported requested languages pass
//! through untouched instead of dropping everything.

use std::collections::HashSet;

use crate::rsnews::model::Article;

/// Codes the detector can emit for our supported set (see lang_code).
const SUPPORTED: &[&str] = &[
    "af", "ar", "bg", "bn", "ca", "cs", "cy", "da", "de", "el", "en", "es", "et", "fa", "fi",
    "fr", "gu", "he", "hi", "hr", "hu", "id", "it", "ja", "kn", "ko", "lt", "lv", "mk", "ml",
    "mr", "ne", "nl", "no", "pa", "pl", "pt", "ro", "ru", "sk", "sl", "so", "sq", "sv", "sw",
    "ta", "te", "th", "tl", "tr", "uk", "ur", "vi", "zh",
];

fn aliases(code: &str) -> HashSet<String> {
    let groups: &[&str] = match code {
        "as" => &["as", "bn"],
        "bn" => &["bn", "as"],
        "hi" => &["hi", "mr", "ne"],
        "mr" => &["mr", "hi", "ne"],
        "ne" => &["ne", "hi", "mr"],
        "no" => &["no", "nb", "nn", "da"],
        "nb" => &["no", "nb", "nn"],
        "nn" => &["no", "nb", "nn"],
        "ms" => &["ms", "id"],
        "id" => &["id", "ms"],
        _ => return HashSet::from([code.to_string()]),
    };
    groups.iter().map(|s| s.to_string()).collect()
}

fn primary(code: &str) -> String {
    code.to_ascii_lowercase().replace('_', "-").split('-').next().unwrap_or("").to_string()
}

/// ISO 639-1 code for a whatlang language, for the subset in SUPPORTED
/// (whatlang has no Welsh/Somali models; those detections return None and
/// the guard keeps the article). Kannada/Malayalam/Nepali are covered.
fn lang_code(lang: whatlang::Lang) -> Option<&'static str> {
    use whatlang::Lang::*;
    Some(match lang {
        Eng => "en", Spa => "es", Por => "pt", Ita => "it", Ben => "bn", Fra => "fr",
        Deu => "de", Ukr => "uk", Ara => "ar", Hin => "hi", Jpn => "ja", Heb => "he",
        Pol => "pl", Kor => "ko", Nob => "nb", Dan => "da", Swe => "sv", Fin => "fi",
        Tur => "tr", Nld => "nl", Hun => "hu", Ces => "cs", Ell => "el", Bul => "bg",
        Mar => "mr", Kan => "kn", Ron => "ro", Slv => "sl", Hrv => "hr", Mkd => "mk",
        Lit => "lt", Lav => "lv", Est => "et", Tam => "ta", Vie => "vi", Urd => "ur",
        Tha => "th", Guj => "gu", Pan => "pa", Ind => "id", Tel => "te", Pes => "fa",
        Mal => "ml", Nep => "ne", Afr => "af", Slk => "sk", Cat => "ca", Tgl => "tl",
        Cmn => "zh", Rus => "ru",
        _ => return None,
    })
}

/// Best-effort primary language code for a short string. None if undetectable.
pub fn detect_language(text: &str) -> Option<String> {
    let text = text.trim();
    if text.chars().count() < 12 {
        return None;
    }
    let info = whatlang::detect(text)?;
    lang_code(info.lang()).map(str::to_string)
}

pub fn filter_by_language(articles: Vec<Article>, language: Option<&str>) -> Vec<Article> {
    let Some(language) = language.filter(|l| !l.is_empty()) else {
        return articles;
    };
    let requested = primary(language);
    let accepted = aliases(&requested);
    if !accepted.iter().any(|code| SUPPORTED.contains(&code.as_str())) {
        return articles; // no detector for this language: pass through
    }
    articles
        .into_iter()
        .filter(|art| {
            let sample = format!("{} {}", art.title, art.description).trim().to_string();
            match detect_language(&sample) {
                None => true,
                Some(code) => accepted.contains(code.as_str()),
            }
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
    fn detects_english() {
        let code = detect_language("The city council approved the annual budget on Tuesday after a long debate");
        assert_eq!(code.as_deref(), Some("en"));
    }

    #[test]
    fn filters_mismatched_language_but_keeps_short() {
        let english = art(
            "City council approves annual budget after long debate",
            "Officials said the plan will fund schools and roads across the district this year",
        );
        let hindi = art(
            "नगर परिषद ने वार्षिक बजट को लंबी बहस के बाद मंजूरी दी",
            "अधिकारियों ने कहा कि योजना से जिले भर में स्कूलों और सड़कों को धन मिलेगा",
        );
        let short = art("Hi", "");
        let kept = filter_by_language(vec![english, hindi, short], Some("en"));
        assert_eq!(kept.len(), 2); // english + short, hindi dropped
    }

    #[test]
    fn no_language_is_passthrough() {
        let arts = vec![art("Anything", "at all")];
        assert_eq!(filter_by_language(arts.clone(), None).len(), 1);
        assert_eq!(filter_by_language(arts, Some("xx")).len(), 1);
    }
}

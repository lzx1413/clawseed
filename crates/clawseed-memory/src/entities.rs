//! Lightweight deterministic entity extraction for retrieval signals.
//!
//! No external NLP service or model is required. Latin proper nouns,
//! acronyms, and jieba-tagged Chinese proper nouns feed an additive entity
//! match score; model-provided keywords are matched by the same helper.

use super::relevance::{EN_STOPWORDS, JIEBA, has_cjk};
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

/// Maximum number of entities extracted from one text.
pub const MAX_ENTITIES: usize = 16;

const EN_ENTITY_STOPWORDS: &[&str] = &[
    "the",
    "this",
    "that",
    "these",
    "those",
    "there",
    "here",
    "when",
    "where",
    "what",
    "which",
    "who",
    "whom",
    "whose",
    "why",
    "how",
    "yes",
    "no",
    "ok",
    "okay",
    "hello",
    "hi",
    "hey",
    "please",
    "thanks",
    "thank",
    "assistant",
    "user",
    "system",
    "memory",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "today",
    "tomorrow",
    "yesterday",
];

fn jieba_entity_tag(tag: &str) -> bool {
    matches!(
        tag,
        "nr" | "nrfg" | "nrt" | "ns" | "nt" | "nz" | "nrf" | "j" | "l" | "i"
    )
}

/// Explicit introductions such as "用户叫张三" / "名字是李四". Jieba does
/// not reliably tag out-of-dictionary personal names, so capture these.
static ZH_NAME_INTRO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:名叫|叫做|名字是|姓名是|名为|叫)\s*([\u{4e00}-\u{9fff}]{2,4})")
        .expect("valid Chinese name regex")
});

/// Extract normalized (lowercase) entity strings from text.
///
/// Chinese proper nouns come from jieba POS tags; Latin names and acronyms
/// come from capitalized tokens. Results are sorted and deduplicated so
/// scoring is deterministic across runs.
pub fn extract_entities(text: &str) -> Vec<String> {
    let mut entities = BTreeSet::new();
    if text.trim().is_empty() {
        return Vec::new();
    }

    // Chinese proper nouns and mixed-script tokens via jieba POS tagging.
    for token in JIEBA.tag(text, false) {
        let word = token.word.trim();
        if word.chars().count() < 2 {
            continue;
        }
        let tag = token.tag;
        let latin = word.chars().all(|c| c.is_ascii_alphanumeric());
        let keep = if has_cjk(word) {
            jieba_entity_tag(tag)
        } else {
            latin && (tag == "nz")
        };
        if keep {
            let lower = word.to_lowercase();
            if !EN_ENTITY_STOPWORDS.contains(&lower.as_str()) {
                entities.insert(lower);
            }
        }
    }

    for capture in ZH_NAME_INTRO.captures_iter(text) {
        if let Some(name) = capture.get(1) {
            entities.insert(name.as_str().to_lowercase());
        }
    }

    // Latin capitalized names/acronyms: Alice, Python, OpenAI, NASA.
    // Single letters and sentence-initial function words are dropped.
    for token in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        if token.len() < 2 || !token.is_ascii() {
            continue;
        }
        let chars: Vec<char> = token.chars().collect();
        let first_upper = chars[0].is_ascii_uppercase();
        let has_alpha = chars.iter().any(|c| c.is_ascii_alphabetic());
        if !has_alpha {
            continue;
        }
        let acronym = token.len() <= 8
            && chars.iter().filter(|c| c.is_ascii_uppercase()).count() >= 2
            && chars
                .iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        if first_upper || acronym {
            let lower = token.to_lowercase();
            if !EN_ENTITY_STOPWORDS.contains(&lower.as_str())
                && !EN_STOPWORDS.contains(&lower.as_str())
            {
                entities.insert(lower);
            }
        }
    }

    entities.into_iter().take(MAX_ENTITIES).collect()
}

fn latin_words(text_lower: &str) -> Vec<&str> {
    text_lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Fraction of query entities present in an entry's key, content, or keywords.
///
/// Chinese entities match as substrings; Latin entities must match whole
/// words so short acronyms do not hit unrelated text.
pub fn entity_match_score(
    query_entities: &[String],
    key: &str,
    content: &str,
    keywords: &[String],
) -> f64 {
    if query_entities.is_empty() {
        return 0.0;
    }
    let text = format!("{key}\n{content}\n{}", keywords.join("\n")).to_lowercase();
    let words = latin_words(&text);
    let matched = query_entities
        .iter()
        .filter(|entity| {
            if has_cjk(entity) {
                text.contains(entity.as_str())
            } else {
                words.contains(&entity.as_str())
            }
        })
        .count();
    #[allow(clippy::cast_precision_loss)]
    let score = matched as f64 / query_entities.len() as f64;
    score.min(1.0)
}

/// Escape a string for a SQL `LIKE ... ESCAPE '\'` substring pattern.
pub fn like_pattern(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 2);
    escaped.push('%');
    for ch in text.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('%');
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_latin_names_and_acronyms() {
        let entities = extract_entities("Alice works at OpenAI on NASA projects");
        assert!(entities.contains(&"alice".to_string()), "{entities:?}");
        assert!(entities.contains(&"openai".to_string()), "{entities:?}");
        assert!(entities.contains(&"nasa".to_string()), "{entities:?}");
    }

    #[test]
    fn drops_common_sentence_words() {
        let entities = extract_entities("What does the user prefer today?");
        assert!(entities.is_empty(), "{entities:?}");
    }

    #[test]
    fn extracts_chinese_proper_nouns() {
        let entities = extract_entities("用户叫张三，在北京的清华大学工作");
        assert!(entities.iter().any(|e| e.contains("张三")), "{entities:?}");
        assert!(
            entities
                .iter()
                .any(|e| e.contains("北京") || e.contains("清华大学")),
            "{entities:?}"
        );
    }

    #[test]
    fn matches_whole_latin_words_only() {
        let entities = vec!["alice".to_string()];
        assert_eq!(
            entity_match_score(&entities, "k", "Alice likes tea", &[]),
            1.0
        );
        assert_eq!(entity_match_score(&entities, "k", "malice", &[]), 0.0);
    }

    #[test]
    fn matches_chinese_entities_and_keywords() {
        let entities = vec!["张三".to_string(), "清华大学".to_string()];
        let score = entity_match_score(&entities, "k", "张三毕业于清华大学", &[]);
        assert_eq!(score, 1.0);
        let score = entity_match_score(&entities, "k", "普通文本", &["张三".to_string()]);
        assert_eq!(score, 0.5);
    }

    #[test]
    fn like_pattern_escapes_wildcards() {
        assert_eq!(like_pattern("a%b_c\\d"), "%a\\%b\\_c\\\\d%");
    }
}

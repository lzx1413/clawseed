//! Query evidence on a 0..=1 scale, independent of BM25 and fusion rank scores.

use jieba_rs::Jieba;
use std::sync::LazyLock;

static JIEBA: LazyLock<Jieba> = LazyLock::new(Jieba::new);

/// Floor for matches backed by vector similarity alone.
///
/// The local multilingual model scores unrelated greetings and events at
/// ~0.46–0.49, so a weak cosine match is not enough evidence on its own to
/// surface a memory. Lexical support only has to clear the configured minimum.
pub const SEMANTIC_ONLY_FLOOR: f64 = 0.65;

/// Maximum number of keywords kept for one memory.
pub const MAX_KEYWORDS: usize = 12;
/// Maximum character length of one keyword.
pub const MAX_KEYWORD_CHARS: usize = 24;

/// Whether a string contains CJK ideographs or kana.
///
/// Hangul is deliberately not matched: cross-language retrieval is out of
/// scope, so Korean text takes the Latin whole-word path instead of the
/// substring path.
pub fn has_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{2fa1f}'
        )
    })
}

/// Clean model-provided keywords: trim, drop empties and duplicates, and cap
/// both the count and the length so a careless model cannot bloat an entry.
pub fn normalize_keywords<I, S>(raw: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out: Vec<String> = Vec::new();
    for keyword in raw {
        let keyword = keyword.as_ref().trim();
        if keyword.is_empty() {
            continue;
        }
        let keyword: String = keyword.chars().take(MAX_KEYWORD_CHARS).collect();
        if out
            .iter()
            .any(|existing| existing.to_lowercase() == keyword.to_lowercase())
        {
            continue;
        }
        out.push(keyword);
        if out.len() == MAX_KEYWORDS {
            break;
        }
    }
    out
}

/// Whether a recalled entry carries enough evidence to be surfaced.
///
/// `lexical_score` is the query-term coverage of the entry. `relevance_score`
/// is the backend score (the stronger of vector similarity and lexical
/// coverage). An entry qualifies with lexical support at or above
/// `min_relevance`, or with a relevance score at or above
/// `max(min_relevance, SEMANTIC_ONLY_FLOOR)`.
pub fn is_supported(lexical_score: f64, relevance_score: Option<f64>, min_relevance: f64) -> bool {
    (lexical_score > 0.0 && lexical_score >= min_relevance)
        || relevance_score.is_some_and(|score| score >= min_relevance.max(SEMANTIC_ONLY_FLOOR))
}

/// English function words: no evidence on their own.
const EN_STOPWORDS: &[&str] = &[
    "the", "an", "and", "or", "of", "to", "in", "on", "at", "is", "are", "was", "be", "it", "this",
    "that", "my", "me", "you", "your", "we", "our", "do", "does", "can", "could", "would",
    "please", "what", "which", "how", "tell", "about",
];

/// Chinese function words, light verbs, pronouns, and conversational filler.
///
/// Content words are deliberately absent: a term is only dropped when it says
/// nothing about what is being asked. Single characters never become terms,
/// so this list only needs the multi-character filler.
const ZH_STOPWORDS: &[&str] = &[
    // Structural particles, prepositions, conjunctions, adverbs
    "的",
    "了",
    "着",
    "过",
    "是",
    "在",
    "有",
    "和",
    "与",
    "跟",
    "或",
    "及",
    "就",
    "都",
    "也",
    "还",
    "又",
    "再",
    "才",
    "只",
    "却",
    "并",
    "而",
    "但",
    "不",
    "没",
    "别",
    "非",
    "很",
    "太",
    "更",
    "最",
    "把",
    "被",
    "给",
    "让",
    "对",
    "从",
    "到",
    "向",
    "往",
    "为",
    "以",
    "于",
    "用",
    "靠",
    "比",
    "像",
    "似",
    "等",
    "得",
    "地",
    "之",
    "其",
    "此",
    "该",
    "各",
    "每",
    "某",
    "何",
    "什",
    "怎",
    "哪",
    "几",
    "多",
    "少",
    "上",
    "下",
    "里",
    "内",
    "中",
    "前",
    "后",
    "时",
    "个",
    "位",
    "条",
    "件",
    "次",
    "种",
    "类",
    "些",
    "点",
    "儿",
    // Sentence-final and interjections
    "吗",
    "呢",
    "吧",
    "啊",
    "呀",
    "哦",
    "嗯",
    "嘛",
    "哈",
    "嘿",
    "喂",
    // Pronouns
    "我",
    "你",
    "他",
    "她",
    "它",
    "咱",
    "谁",
    "这",
    "那",
    "我们",
    "你们",
    "他们",
    "她们",
    "它们",
    "自己",
    "大家",
    "别人",
    // Light verbs
    "能",
    "会",
    "要",
    "想",
    "说",
    "看",
    "听",
    "做",
    "去",
    "来",
    "回",
    "出",
    "进",
    "开",
    "关",
    "吃",
    "喝",
    "买",
    "卖",
    "找",
    "查",
    "问",
    "帮",
    "请",
    // Modals and request filler
    "可以",
    "应该",
    "需要",
    "想要",
    "打算",
    "准备",
    "帮我",
    "帮忙",
    "麻烦",
    "请你",
    "请问",
    "谢谢",
    "感谢",
    "告诉",
    "看看",
    "查一下",
    "问一下",
    "一下",
    "一些",
    "一点",
    "一种",
    "一个",
    "一起",
    "一直",
    "一样",
    "一般",
    // Question words and patterns
    "什么",
    "怎么",
    "怎样",
    "怎么样",
    "为什么",
    "哪些",
    "哪个",
    "哪里",
    "哪儿",
    "这个",
    "那个",
    "这些",
    "那些",
    "这里",
    "那里",
    "这样",
    "那样",
    "这么",
    "那么",
    "多少",
    "是不是",
    "有没有",
    "能不能",
    "可不可以",
    "好不好",
    "对不对",
    "行不行",
    // Connectives
    "因为",
    "所以",
    "但是",
    "不过",
    "而且",
    "或者",
    "然后",
    "于是",
    "虽然",
    "如果",
    "只要",
    "只有",
    "就是",
    "还是",
    "不是",
    "没有",
    "不要",
    "不会",
    "不能",
    "不用",
    // Hedges and time words that carry no topical evidence
    "知道",
    "觉得",
    "认为",
    "希望",
    "时候",
    "今天",
    "明天",
    "昨天",
    "现在",
    "刚才",
    "上次",
    "之前",
    "以后",
    "之后",
    "当时",
    "那时",
    "这时",
];

pub struct LexicalQuery {
    terms: Vec<String>,
}

impl LexicalQuery {
    /// Extract the query terms: segment Chinese with jieba's precise mode, split
    /// Latin text on non-alphanumeric characters, then drop function words and
    /// filler.
    ///
    /// Precise mode keeps dictionary compounds whole (今天天气 is one term), so
    /// such a term only matches text containing that exact run. HMM discovery
    /// is off because it invents over-specific compounds such as 喝拿铁.
    pub fn new(query: &str) -> Self {
        let mut terms = Vec::new();
        for segment in query.split(|c: char| !c.is_alphanumeric()) {
            if segment.is_empty() {
                continue;
            }
            for token in JIEBA.cut(segment, false) {
                let word = token.word.to_lowercase();
                if word.is_empty() {
                    continue;
                }
                // Single characters are insufficient evidence in any script:
                // as a substring 好 would hit 爱好, and as a whole word 茶
                // would miss 喝茶. Only words of two or more characters count.
                if word.chars().count() >= 2
                    && (if has_cjk(&word) {
                        !ZH_STOPWORDS.contains(&word.as_str())
                    } else {
                        !EN_STOPWORDS.contains(&word.as_str())
                    })
                {
                    terms.push(word);
                }
            }
        }
        terms.sort();
        terms.dedup();
        Self { terms }
    }

    /// Extracted terms, sorted and deduplicated.
    pub fn terms(&self) -> &[String] {
        &self.terms
    }

    /// Fraction of query terms found in an entry's key, content, or keywords.
    ///
    /// Entry text is never segmented: Chinese terms match as substrings, which
    /// keeps the two sides independent of segmentation differences, while Latin
    /// terms must match whole words so "car" never matches "cartography".
    pub fn score(&self, key: &str, content: &str, keywords: &[String]) -> f64 {
        if self.terms.is_empty() {
            return 0.0;
        }
        let text = format!("{key}\n{content}\n{}", keywords.join("\n")).to_lowercase();
        let words = text
            .split(|c: char| !c.is_alphanumeric())
            .collect::<Vec<_>>();
        let matched = self
            .terms
            .iter()
            .filter(|term| {
                if has_cjk(term) {
                    text.contains(term.as_str())
                } else {
                    words.contains(&term.as_str())
                }
            })
            .count();
        #[allow(clippy::cast_precision_loss)]
        {
            matched as f64 / self.terms.len() as f64
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(query: &str) -> Vec<String> {
        LexicalQuery::new(query).terms().to_vec()
    }

    #[test]
    fn lexical_support_at_minimum_passes() {
        assert!(is_supported(0.3, Some(0.3), 0.3));
        assert!(is_supported(1.0, None, 0.3));
    }

    #[test]
    fn weak_lexical_support_is_rejected() {
        // One term of four is below the minimum, and a weak vector score does
        // not make up for it.
        assert!(!is_supported(0.25, Some(0.4), 0.3));
        assert!(!is_supported(0.25, None, 0.3));
        // A strong semantic match qualifies on its own.
        assert!(is_supported(0.25, Some(0.9), 0.3));
    }

    #[test]
    fn semantic_only_match_needs_the_floor() {
        assert!(!is_supported(0.0, Some(0.4), 0.3));
        assert!(!is_supported(0.0, Some(0.64), 0.3));
        assert!(is_supported(0.0, Some(0.65), 0.3));
        assert!(!is_supported(0.0, None, 0.3));
    }

    #[test]
    fn configured_minimum_above_the_floor_wins() {
        assert!(!is_supported(0.0, Some(0.7), 0.8));
        assert!(is_supported(0.0, Some(0.8), 0.8));
        assert!(is_supported(0.8, Some(0.0), 0.8));
    }

    #[test]
    fn lexical_score_is_term_coverage() {
        let query = LexicalQuery::new("Rust weather travel music");
        assert!((query.score("k", "Rust and weather", &[]) - 0.5).abs() < f64::EPSILON);
        assert_eq!(query.score("k", "unrelated note", &[]), 0.0);
    }

    #[test]
    fn latin_terms_drop_stopwords_and_single_characters() {
        assert_eq!(terms("What is my timezone?"), vec!["timezone"]);
        assert_eq!(terms("a b cd"), vec!["cd"]);
    }

    #[test]
    fn chinese_query_is_segmented_into_words() {
        assert_eq!(terms("咖啡偏好"), vec!["偏好", "咖啡"]);
        // Precise mode keeps a dictionary compound such as 今天天气 as one term;
        // 怎么样 is a question pattern and is dropped.
        assert_eq!(terms("今天天气怎么样"), vec!["今天天气"]);
    }

    #[test]
    fn chinese_filler_is_dropped_but_content_words_stay() {
        // 帮 / 我 / 查 / 一下 / 上次 / 说 / 的 / 那个 are filler; 咖啡豆 and 产地
        // carry the topic.
        assert_eq!(
            terms("帮我查一下上次说的那个咖啡豆的产地"),
            vec!["产地", "咖啡豆"]
        );
        assert_eq!(terms("喜欢喝茶"), vec!["喜欢", "喝茶"]);
        // A single character is never a term, as with Latin text.
        assert!(terms("猫").is_empty());
        assert!(terms("好").is_empty());
    }

    #[test]
    fn mixed_script_query_keeps_both_sides() {
        assert_eq!(terms("Rust编程"), vec!["rust", "编程"]);
    }

    #[test]
    fn chinese_score_is_word_coverage_over_substrings() {
        let query = LexicalQuery::new("咖啡 偏好");
        assert!((query.score("k", "用户喜欢喝咖啡", &[]) - 0.5).abs() < f64::EPSILON);
        assert!((query.score("k", "用户的咖啡偏好是拿铁", &[]) - 1.0).abs() < f64::EPSILON);
        assert_eq!(query.score("k", "用户喜欢喝茶", &[]), 0.0);
    }

    #[test]
    fn keywords_contribute_to_the_score() {
        let query = LexicalQuery::new("咖啡 偏好");
        let keywords = vec!["咖啡".to_string(), "饮品".to_string()];
        assert!((query.score("k", "用户每天早上喝一杯拿铁", &keywords) - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn latin_terms_match_whole_words_only() {
        let query = LexicalQuery::new("car");
        assert_eq!(query.score("k", "cartography", &[]), 0.0);
        assert!((query.score("k", "a car", &[]) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn normalize_keywords_trims_dedupes_and_caps() {
        let raw = vec![
            "  咖啡 ".to_string(),
            "咖啡".to_string(),
            String::new(),
            "Rust".to_string(),
            "rust".to_string(),
        ];
        assert_eq!(normalize_keywords(raw), vec!["咖啡", "Rust"]);

        let many: Vec<String> = (0..20).map(|i| format!("k{i}")).collect();
        assert_eq!(normalize_keywords(many).len(), MAX_KEYWORDS);

        let long = vec!["字".repeat(100)];
        assert_eq!(
            normalize_keywords(long)[0].chars().count(),
            MAX_KEYWORD_CHARS
        );
    }
}

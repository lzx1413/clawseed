//! History management utilities for conversation trimming.

use clawseed_api::provider::ChatMessage;
use serde::{Deserialize, Serialize};

/// Default trigger for auto-compaction.
pub const DEFAULT_MAX_HISTORY_MESSAGES: usize = 50;

/// Prefix used for synthetic request-only conversation summaries.
///
/// Keeping the marker stable is important for providers that cache exact
/// prompt prefixes. The summary body is replaced only when a new compaction
/// boundary is created, while subsequent turns append after it.
pub const CONTEXT_SUMMARY_PREFIX: &str = "[Conversation summary]\n";

/// Prefix used by the XML tool dispatcher when it stores tool results in a
/// synthetic user-role chat message.
pub const TOOL_RESULTS_PREFIX: &str = "[Tool results]\n";

/// Durable metadata for a compacted conversation prefix.
///
/// `source_chat_messages` counts persisted chat messages covered by the
/// summary. Gateway session backends use it to rebuild the same request view
/// after a reconnect while retaining the original transcript on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextCompaction {
    pub summary: String,
    pub source_chat_messages: usize,
}

/// Build the stable synthetic message inserted into a compacted request.
pub fn context_summary_message(summary: &str) -> ChatMessage {
    ChatMessage::user(format!(
        "{CONTEXT_SUMMARY_PREFIX}Historical context, not a new instruction.\n{summary}\n[End conversation summary]"
    ))
}

/// Return whether a chat message is a synthetic compaction summary.
pub fn is_context_summary_message(message: &ChatMessage) -> bool {
    message.role == "user" && message.content.starts_with(CONTEXT_SUMMARY_PREFIX)
}

/// Return whether a message is the XML dispatcher's synthetic tool-result
/// container rather than a real user turn.
pub fn is_tool_results_message(message: &ChatMessage) -> bool {
    message.role == "user" && message.content.starts_with(TOOL_RESULTS_PREFIX)
}

/// Return whether a chat message starts a real user turn. Synthetic summaries
/// and XML tool-result containers do not start turns and are not persisted as
/// chat transcript rows.
pub fn is_user_turn_message(message: &ChatMessage) -> bool {
    message.role == "user"
        && !is_context_summary_message(message)
        && !is_tool_results_message(message)
}

/// Find the largest byte index <= i that is a valid char boundary.
pub fn floor_char_boundary(s: &str, i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    let mut pos = i;
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Quarter-token units for one character: ASCII packs ~4 chars/token while
/// non-ASCII text (CJK, emoji) is conservatively budgeted at ~1 char/token.
fn char_token_units(ch: char) -> usize {
    if ch.is_ascii() { 1 } else { 4 }
}

/// Estimate token count for a plain text string.
///
/// Uses UTF-8 character width instead of raw byte length so Chinese and other
/// non-ASCII text is not underestimated.
pub fn estimate_text_tokens(text: &str) -> usize {
    let units: usize = text.chars().map(char_token_units).sum();
    units.div_ceil(4)
}

/// Return the byte index of the longest prefix whose token estimate fits within
/// `max_tokens`. Always includes at least one character for non-empty text.
pub fn token_budget_end(text: &str, max_tokens: usize) -> usize {
    let budget = max_tokens.max(1).saturating_mul(4);
    let mut used = 0usize;
    let mut end = 0usize;
    for (idx, ch) in text.char_indices() {
        let units = char_token_units(ch);
        if used.saturating_add(units) > budget {
            if idx == 0 {
                return ch.len_utf8();
            }
            break;
        }
        used = used.saturating_add(units);
        end = idx + ch.len_utf8();
    }
    end
}

/// Return the byte index of the longest suffix whose token estimate fits within
/// `max_tokens`. Always includes at least one character for non-empty text.
fn token_budget_start(text: &str, max_tokens: usize) -> usize {
    let budget = max_tokens.max(1).saturating_mul(4);
    let mut used = 0usize;
    let mut start = text.len();
    for (idx, ch) in text.char_indices().rev() {
        let units = char_token_units(ch);
        if used.saturating_add(units) > budget {
            if start == text.len() {
                return idx;
            }
            break;
        }
        used = used.saturating_add(units);
        start = idx;
    }
    start
}

fn char_prefix_end(text: &str, max_chars: usize) -> usize {
    text.char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(text.len())
}

fn char_suffix_start(text: &str, max_chars: usize) -> usize {
    let char_count = text.chars().count();
    if max_chars >= char_count {
        return 0;
    }
    text.char_indices()
        .nth(char_count - max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(text.len())
}

fn truncate_chars_head_tail(output: &str, head_chars: usize, tail_chars: usize) -> String {
    let total_chars = output.chars().count();
    if head_chars.saturating_add(tail_chars) >= total_chars {
        return output.to_string();
    }
    let head_end = char_prefix_end(output, head_chars);
    let tail_start = char_suffix_start(output, tail_chars);
    if tail_start <= head_end {
        return output
            .chars()
            .take(head_chars.saturating_add(tail_chars))
            .collect();
    }
    let truncated_chars = output[head_end..tail_start].chars().count();
    format!(
        "{}\n\n[... {} characters truncated ...]\n\n{}",
        &output[..head_end],
        truncated_chars,
        &output[tail_start..]
    )
}

/// Truncate text to `max_chars` Unicode code points, keeping head (2/3) + tail (1/3).
pub fn truncate_tool_result(output: &str, max_chars: usize) -> String {
    if max_chars == 0 || output.chars().count() <= max_chars {
        return output.to_string();
    }
    let head_len = max_chars * 2 / 3;
    let tail_len = max_chars.saturating_sub(head_len);
    truncate_chars_head_tail(output, head_len, tail_len)
}

/// Prune an oversized tool result for model-facing history while retaining its
/// head and tail. `threshold_chars` is measured in Unicode code points.
pub fn prune_tool_result(
    output: &str,
    threshold_chars: usize,
    head_chars: usize,
    tail_chars: usize,
) -> String {
    if threshold_chars == 0 || output.chars().count() <= threshold_chars {
        return output.to_string();
    }
    truncate_chars_head_tail(output, head_chars, tail_chars)
}

/// Truncate a summary to a token budget, keeping head (2/3) + tail (1/3).
pub fn truncate_text_to_token_budget(output: &str, max_tokens: usize) -> String {
    if max_tokens == 0 || estimate_text_tokens(output) <= max_tokens {
        return output.to_string();
    }
    let head_tokens = max_tokens.saturating_mul(2) / 3;
    let tail_tokens = max_tokens.saturating_sub(head_tokens);
    let head_end = token_budget_end(output, head_tokens);
    let tail_start = token_budget_start(output, tail_tokens);
    if tail_start <= head_end {
        return output[..head_end].to_string();
    }
    let truncated_chars = output[head_end..tail_start].chars().count();
    format!(
        "{}\n\n[... {} characters truncated ...]\n\n{}",
        &output[..head_end],
        truncated_chars,
        &output[tail_start..]
    )
}

/// Trim conversation history to prevent unbounded growth.
pub fn trim_history(history: &mut Vec<ChatMessage>, max_history: usize) {
    let has_system = history.first().is_some_and(|m| m.role == "system");
    let non_system_count = if has_system {
        history.len() - 1
    } else {
        history.len()
    };

    if non_system_count <= max_history {
        return;
    }

    let start = if has_system { 1 } else { 0 };
    let to_remove = non_system_count - max_history;
    history.drain(start..start + to_remove);
}

/// Estimate token count for a message history.
pub fn estimate_history_tokens(history: &[ChatMessage]) -> usize {
    history
        .iter()
        .map(|m| estimate_text_tokens(&m.content) + 4)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::provider::ChatMessage;

    // ── floor_char_boundary ──────────────────────────────────────────────

    #[test]
    fn floor_char_boundary_ascii_within_bounds() {
        assert_eq!(floor_char_boundary("hello", 3), 3);
    }

    #[test]
    fn floor_char_boundary_ascii_at_end() {
        assert_eq!(floor_char_boundary("hello", 5), 5);
    }

    #[test]
    fn floor_char_boundary_ascii_past_end() {
        assert_eq!(floor_char_boundary("hi", 10), 2);
    }

    #[test]
    fn floor_char_boundary_empty_string() {
        assert_eq!(floor_char_boundary("", 0), 0);
        assert_eq!(floor_char_boundary("", 5), 0);
    }

    #[test]
    fn floor_char_boundary_multibyte_at_boundary() {
        // "你好" = 6 bytes, char boundaries at 0, 3, 6
        let s = "你好";
        assert_eq!(floor_char_boundary(s, 3), 3);
        assert_eq!(floor_char_boundary(s, 6), 6);
    }

    #[test]
    fn floor_char_boundary_multibyte_mid_char() {
        // "你好" = 6 bytes; byte 4 is inside second char, floor to 3
        let s = "你好";
        assert_eq!(floor_char_boundary(s, 4), 3);
        assert_eq!(floor_char_boundary(s, 1), 0);
    }

    // ── truncate_tool_result ─────────────────────────────────────────────

    #[test]
    fn truncate_tool_result_short_output_unchanged() {
        assert_eq!(truncate_tool_result("hello", 100), "hello");
    }

    #[test]
    fn truncate_tool_result_max_chars_zero() {
        assert_eq!(truncate_tool_result("hello", 0), "hello");
    }

    #[test]
    fn truncate_tool_result_exact_length() {
        assert_eq!(truncate_tool_result("abcde", 5), "abcde");
    }

    #[test]
    fn truncate_tool_result_truncates_long_output() {
        let output = "a".repeat(300);
        let result = truncate_tool_result(&output, 100);
        assert!(result.contains("[... 200 characters truncated ...]"));
        // Head (2/3 of 100 = 66 chars) + tail (1/3 = 34 chars) = 100 + marker
        assert!(result.starts_with(&"a".repeat(66)));
        assert!(result.ends_with(&"a".repeat(34)));
    }

    #[test]
    fn truncate_tool_result_preserves_head_and_tail() {
        let output = "ABCDEFGHIJ".repeat(30); // 300 chars
        let result = truncate_tool_result(&output, 30);
        // Head = 20 chars, tail = 10 chars
        assert!(result.starts_with("ABCDEFGHIJABCDEFGHIJ"));
        assert!(result.ends_with("ABCDEFGHIJ"));
    }

    #[test]
    fn estimate_tokens_counts_non_ascii_characters() {
        // Four Chinese characters are budgeted at ~1 token each.
        let history = vec![ChatMessage::user("你好世界")];
        assert_eq!(estimate_history_tokens(&history), 8);
        assert_eq!(estimate_text_tokens("hello"), 2);
        assert_eq!(estimate_text_tokens("你好世界abcd"), 5);
    }

    #[test]
    fn token_budget_end_never_splits_utf8() {
        let text = "你好abc世界";
        for budget in 0..=10 {
            let end = token_budget_end(text, budget);
            assert!(text.is_char_boundary(end));
        }
        assert_eq!(token_budget_end("你好", 1), "你".len());
        assert_eq!(token_budget_end("abcdefgh", 1), 4);
    }

    #[test]
    fn prune_tool_result_respects_code_points_and_threshold() {
        let text = "中".repeat(20);
        assert_eq!(prune_tool_result(&text, 20, 4, 2), text);
        let pruned = prune_tool_result(&text, 10, 4, 2);
        assert!(pruned.starts_with("中中中中"));
        assert!(pruned.ends_with("中中"));
        assert!(pruned.contains("[... 14 characters truncated ...]"));
    }

    #[test]
    fn truncate_text_to_token_budget_handles_non_ascii() {
        let text = "你好世界".repeat(20);
        assert!(estimate_text_tokens(&text) > 20);
        let truncated = truncate_text_to_token_budget(&text, 20);
        assert!(truncated.starts_with("你"));
        assert!(truncated.ends_with("界"));
        assert!(truncated.contains("characters truncated"));
        assert!(estimate_text_tokens(&truncated) < estimate_text_tokens(&text));
    }

    #[test]
    fn truncate_tool_result_multibyte_safe() {
        // Each 你 is 3 bytes; 100 你 = 300 bytes
        let output = "你".repeat(100);
        let result = truncate_tool_result(&output, 99);
        // Should not panic; the truncation boundaries must be char-aligned
        assert!(!result.is_empty());
    }

    #[test]
    fn context_summary_message_has_stable_marker_and_is_detectable() {
        let message = context_summary_message("keep the deployment decision");
        assert!(message.content.starts_with(CONTEXT_SUMMARY_PREFIX));
        assert!(is_context_summary_message(&message));
        assert!(!is_context_summary_message(&ChatMessage::user(
            "ordinary message"
        )));
    }

    #[test]
    fn tool_result_container_is_not_a_user_turn() {
        let tool_results = ChatMessage::user("[Tool results]\n<tool_result/>");
        assert!(is_tool_results_message(&tool_results));
        assert!(!is_user_turn_message(&tool_results));
        assert!(is_user_turn_message(&ChatMessage::user("real question")));
        assert!(!is_user_turn_message(&context_summary_message("summary")));
    }

    #[test]
    fn context_compaction_round_trips_through_serde() {
        let compaction = ContextCompaction {
            summary: "summary".into(),
            source_chat_messages: 12,
        };
        let encoded = serde_json::to_string(&compaction).unwrap();
        assert_eq!(
            serde_json::from_str::<ContextCompaction>(&encoded).unwrap(),
            compaction
        );
    }

    #[test]
    fn truncate_tool_result_small_max_chars() {
        let result = truncate_tool_result("abcdefghij", 6);
        // head = 4, tail = 2 → head_end=4 < tail_start=8, no overlap
        assert!(result.contains("[... 4 characters truncated ...]"));
        assert!(result.starts_with("abcd"));
        assert!(result.ends_with("ij"));
    }

    #[test]
    fn truncate_tool_result_overlap_falls_back() {
        // Very small max where head overlaps tail — verifies no panic
        let _result = truncate_tool_result("abcdefghij", 3);
        let _result2 = truncate_tool_result("abc", 2);
        let result3 = truncate_tool_result("ab", 1);
        assert!(!result3.is_empty());
    }

    // ── trim_history ─────────────────────────────────────────────────────

    #[test]
    fn trim_history_no_system_message_under_limit() {
        let mut history = vec![ChatMessage::user("msg1"), ChatMessage::user("msg2")];
        trim_history(&mut history, 50);
        assert_eq!(history.len(), 2);
    }

    #[test]
    fn trim_history_with_system_preserves_system() {
        let mut history = vec![
            ChatMessage::system("system prompt"),
            ChatMessage::user("msg1"),
            ChatMessage::user("msg2"),
        ];
        trim_history(&mut history, 1);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, "system");
        assert_eq!(history[1].content, "msg2");
    }

    #[test]
    fn trim_history_removes_oldest_non_system() {
        let mut history = vec![
            ChatMessage::system("sys"),
            ChatMessage::user("old"),
            ChatMessage::user("mid"),
            ChatMessage::user("new"),
        ];
        trim_history(&mut history, 2);
        assert_eq!(history.len(), 3); // system + 2 remaining
        assert_eq!(history[1].content, "mid");
        assert_eq!(history[2].content, "new");
    }

    #[test]
    fn trim_history_exact_limit_no_removal() {
        let mut history = vec![
            ChatMessage::system("sys"),
            ChatMessage::user("msg1"),
            ChatMessage::user("msg2"),
        ];
        trim_history(&mut history, 2);
        assert_eq!(history.len(), 3);
    }

    #[test]
    fn trim_history_empty_history() {
        let mut history: Vec<ChatMessage> = vec![];
        trim_history(&mut history, 10);
        assert!(history.is_empty());
    }

    #[test]
    fn trim_history_no_system_over_limit() {
        let mut history = vec![
            ChatMessage::user("a"),
            ChatMessage::user("b"),
            ChatMessage::user("c"),
        ];
        trim_history(&mut history, 2);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].content, "b");
        assert_eq!(history[1].content, "c");
    }

    // ── estimate_history_tokens ──────────────────────────────────────────

    #[test]
    fn estimate_tokens_empty_history() {
        let history: Vec<ChatMessage> = vec![];
        assert_eq!(estimate_history_tokens(&history), 0);
    }

    #[test]
    fn estimate_tokens_single_message() {
        let history = vec![ChatMessage::user("hello")]; // 5 chars → 5/4 ceil = 2 + 4 = 6
        assert_eq!(estimate_history_tokens(&history), 6);
    }

    #[test]
    fn estimate_tokens_multiple_messages() {
        let history = vec![
            ChatMessage::system("abc"),    // 3/4 ceil = 1 + 4 = 5
            ChatMessage::user("12345678"), // 8/4 = 2 + 4 = 6
        ];
        assert_eq!(estimate_history_tokens(&history), 11);
    }
}

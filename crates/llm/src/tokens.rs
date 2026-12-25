//! Cheap token estimator. Matches opencoder's heuristic (`length / 4`) closely
//! enough to drive compaction thresholds without calling the model — so
//! compaction can fire on the very first round before any `usage` is reported.

use opencoder_core::Message;

pub const CHARS_PER_TOKEN: usize = 4;
const PER_MESSAGE_OVERHEAD: usize = 4;

/// Convert a precomputed Unicode scalar (`char`) count to estimated tokens
/// (`ceil(chars / CHARS_PER_TOKEN)`).
#[inline]
pub fn estimate_from_chars(chars: usize) -> usize {
    chars.div_ceil(CHARS_PER_TOKEN)
}

/// Estimate tokens in a raw string (≈ chars/4, minimum 1 for non-empty).
#[inline]
pub fn estimate(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    estimate_from_chars(opencoder_core::str_char_count(text))
}

/// Estimate tokens for a slice of messages: sum of each message's full
/// content (text + reasoning + tool-use input + tool-result content) plus a
/// small structural overhead per message, without intermediate String allocs.
pub fn estimate_messages(messages: &[Message]) -> usize {
    messages
        .iter()
        .map(|m| {
            estimate_from_chars(m.estimated_char_count())
                .saturating_add(retained_reasoning(m))
                .saturating_add(PER_MESSAGE_OVERHEAD)
        })
        .sum()
}

/// Estimate tokens for a slice of messages **without** the per-message
/// structural overhead. Matches the live-tracking model used by
/// `track_context` / `finalize_assistant` (which count content only, not
/// framing), so that the replay/resume `context_used` value matches what
/// streaming would have accumulated over the same transcript.
pub fn estimate_messages_for_display(messages: &[Message]) -> usize {
    messages
        .iter()
        .map(|m| {
            estimate_from_chars(m.estimated_char_count()).saturating_add(retained_reasoning(m))
        })
        .sum()
}

/// Estimate tokens for the full session transcript that will be sent to the
/// model (system prompt text + all messages).
pub fn estimate_transcript(system: &str, messages: &[Message]) -> usize {
    estimate(system) + estimate_messages(messages)
}

fn retained_reasoning(message: &Message) -> usize {
    if message.provider_state.is_some() {
        usize::try_from(message.usage.reasoning_tokens).unwrap_or(usize::MAX)
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_zero() {
        assert_eq!(estimate(""), 0);
    }

    #[test]
    fn roughly_chars_divided_by_four_rounding_up() {
        // 8 chars → 2 tokens
        assert_eq!(estimate("abcdefgh"), 2);
        // 9 chars → 3 tokens (ceil)
        assert_eq!(estimate("abcdefghi"), 3);
        // 1 char → 1 token
        assert_eq!(estimate("a"), 1);
    }

    #[test]
    fn non_ascii_counts_codepoints() {
        // 4 hanzi → 1 token (length-based heuristic, not BPE — deliberately cheap)
        assert_eq!(estimate("你好世界"), 1);
    }

    #[test]
    fn estimate_messages_grows_with_count() {
        let m1 = Message::user("id1", "abcdefgh"); // "abcdefgh\n" 9ch → 3 + 4 = 7
        let m2 = Message::assistant("id2"); // 0 + 4 = 4
        let total = estimate_messages(&[m1, m2]);
        assert_eq!(total, 11);
    }

    #[test]
    fn estimate_messages_for_display_excludes_overhead() {
        let m1 = Message::user("id1", "abcdefgh"); // 9ch -> 3 tokens (no +4 overhead)
        let m2 = Message::assistant("id2"); // 0 tokens (no +4 overhead)
        let total = estimate_messages_for_display(&[m1, m2]);
        assert_eq!(
            total, 3,
            "display estimate must exclude per-message overhead"
        );
        // Contrast: estimate_messages includes +4/msg overhead = 3+4 + 0+4 = 11
        assert_eq!(
            estimate_messages(&[Message::user("id1", "abcdefgh"), Message::assistant("id2")]),
            11
        );
    }

    #[test]
    fn estimate_transcript_combines_system_and_messages() {
        let sys = "abcdefgh"; // 2 tokens
        let m1 = Message::user("id1", "abcdefgh"); // 3 + 4 = 7
        let total = estimate_transcript(sys, &[m1]);
        assert_eq!(total, 9); // 2 + 7
    }

    #[test]
    fn estimate_transcript_empty_both_is_zero() {
        assert_eq!(estimate_transcript("", &[]), 0);
    }

    #[test]
    fn estimate_messages_counts_tool_results_and_tool_use() {
        use opencoder_core::ContentBlock;
        use serde_json::json;

        let mut m = Message::assistant("id1");
        m.blocks.push(ContentBlock::ToolUse {
            id: "call_1".into(),
            name: "bash".into(),
            input: json!({"cmd": "ls -la"}),
        });
        m.blocks.push(ContentBlock::ToolResult {
            tool_use_id: "call_1".into(),
            content: "x".repeat(400),
            is_error: false,
            images: Vec::new(),
        });
        let total = estimate_messages(&[m]);
        assert!(
            total > 100,
            "tool result (400ch) must be counted, got {total}"
        );
    }
}

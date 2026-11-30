//! Cross-reset view state: which `ChatView` fields survive a transcript rebuild.
//!
//! Every rebuild path — the store-aware parent rebuild (`replay::rebuild_after_reset`),
//! the store-free nested fold (`reset_fold::rebuild_view_from_messages`, reached from
//! `ChatView::apply`) and the inline remote replay in the app loop — replaces the whole
//! view. The transcript never encodes the user's view-wide disclosure choices, so a
//! rebuild that starts from `Default` would silently re-expand what the user had folded.
//! This module is the single place that defines the carried set; the per-path
//! carry-overs that depend on the rebuild mode (in-flight echo vs. compaction, token
//! floor vs. store availability) stay with their paths.

use crate::chat::ChatView;

/// Copy the sticky view-wide disclosure choices from `previous` onto `rebuilt`.
///
/// `subagents_collapsed` is the user's disclosure choice for the transcript and is
/// never re-armed — not by `begin_turn`, so not by a reset either. `live_collapsed` is
/// re-armed only by a newly admitted running turn; a mid-run compaction or
/// clear-context rebuild continues the same turn, so the choice carries over as well.
/// Pure: reads `previous`, writes nothing but `rebuilt`.
pub(crate) fn carry_view_state(previous: &ChatView, rebuilt: &mut ChatView) {
    rebuilt.subagents_collapsed = previous.subagents_collapsed;
    rebuilt.live_collapsed = previous.live_collapsed;
}

#[cfg(test)]
mod tests {
    use super::carry_view_state;
    use crate::chat::ChatView;

    #[test]
    fn carries_both_disclosure_flags_and_nothing_else() {
        let previous = ChatView {
            subagents_collapsed: true,
            live_collapsed: true,
            annotation_text: Some("not part of the carried set".into()),
            ..Default::default()
        };
        let mut rebuilt = ChatView {
            tokens_total: 7,
            ..Default::default()
        };
        carry_view_state(&previous, &mut rebuilt);
        assert!(rebuilt.subagents_collapsed);
        assert!(rebuilt.live_collapsed);
        assert_eq!(rebuilt.annotation_text, None);
        assert_eq!(rebuilt.tokens_total, 7);
    }

    #[test]
    fn previous_view_is_the_authority_in_both_directions() {
        let previous = ChatView {
            subagents_collapsed: true,
            ..Default::default()
        };
        let mut rebuilt = ChatView {
            live_collapsed: true,
            ..Default::default()
        };
        carry_view_state(&previous, &mut rebuilt);
        assert!(
            rebuilt.subagents_collapsed,
            "folded subagent groups stay folded"
        );
        assert!(
            !rebuilt.live_collapsed,
            "an expanded previous view wins over the template"
        );
    }
}

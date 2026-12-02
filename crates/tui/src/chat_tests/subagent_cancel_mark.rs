//! Terminal-state accounting of subagent rows (`mark_subagent_done`,
//! `mark_subagent_cancelled`, the `SubagentEnd` arm): a child is counted
//! against `subagents_running` EXACTLY once - on the running->done flip. The
//! optimistic mark of a user cancel (`\u{2715}\u{2715}` on the row button)
//! is that flip, so the real `SubagentEnd{cancelled}` frame that follows
//! only refreshes the row's fields and never counts the child again.

use super::*;

const CANCELLED_BADGE: &str = "\u{2298} cancelled";

fn start(v: &mut ChatView, id: &str) {
    v.apply(&SessionEvent::SubagentStart {
        id: id.into(),
        kind: "explore".into(),
        prompt: format!("dig {id}"),
        child_session_id: format!("c-{id}"),
    });
}

fn end(v: &mut ChatView, id: &str, ok: bool, cancelled: bool, summary: &str) {
    v.apply(&SessionEvent::SubagentEnd {
        id: id.into(),
        ok,
        cancelled,
        summary: summary.into(),
    });
}

/// `(done, ok, cancelled, summary)` of the subagent block `id`.
fn state(v: &ChatView, id: &str) -> Option<(bool, bool, bool, String)> {
    v.blocks.iter().rev().find_map(|b| match b {
        ChatBlock::Subagent {
            id: bid,
            done,
            ok,
            cancelled,
            summary,
            ..
        } if bid == id => Some((*done, *ok, *cancelled, summary.clone())),
        _ => None,
    })
}

fn marker_count(v: &ChatView) -> usize {
    v.blocks
        .iter()
        .filter(|b| matches!(b, ChatBlock::Marker(_)))
        .count()
}

/// The observable flow of a user cancel: the optimistic mark flips the row
/// to the `cancelled` badge right away and counts the child; the real
/// `SubagentEnd{cancelled}` frame (same summary as the runner emits) then
/// leaves the row and the running count as they are - `0`, not a
/// saturating underflow or a leaked count.
#[test]
fn optimistic_cancel_flips_the_row_and_the_real_frame_does_not_count_again() {
    let mut v = ChatView::default();
    start(&mut v, "s");
    assert_eq!(v.subagents_running, 1);
    assert!(block_text(&v).contains("running"));

    assert!(
        v.mark_subagent_cancelled("s"),
        "a running child flips to done"
    );
    assert_eq!(
        state(&v, "s"),
        Some((true, false, true, "cancelled".into()))
    );
    assert_eq!(v.subagents_running, 0, "counted by the optimistic mark");
    let row = block_text(&v);
    assert!(row.contains(CANCELLED_BADGE), "{row}");
    assert!(
        !row.contains("running"),
        "no spinner on a cancelled row: {row}"
    );
    assert!(row.contains("  cancelled"), "summary shown: {row}");

    end(&mut v, "s", false, true, "cancelled");
    assert_eq!(
        state(&v, "s"),
        Some((true, false, true, "cancelled".into()))
    );
    assert_eq!(
        v.subagents_running, 0,
        "the real frame must not count twice"
    );
    assert_eq!(marker_count(&v), 0, "no fallback marker for a held block");

    // A duplicate frame (replay + live) is equally inert.
    end(&mut v, "s", false, true, "cancelled");
    assert_eq!(v.subagents_running, 0);
    assert_eq!(marker_count(&v), 0);
}

/// A late frame still REFRESHES the fields: a child that finished normally
/// in the race window before the cancel token fired is corrected to its real
/// terminal shape, and the running count stays untouched.
#[test]
fn late_terminal_frame_refreshes_the_fields_of_an_already_done_row() {
    let mut v = ChatView::default();
    start(&mut v, "s");
    assert!(v.mark_subagent_cancelled("s"));
    end(&mut v, "s", true, false, "(3 tool calls) the real result");
    assert_eq!(
        state(&v, "s"),
        Some((true, true, false, "(3 tool calls) the real result".into()))
    );
    assert_eq!(v.subagents_running, 0);
    let row = block_text(&v);
    assert!(row.contains("\u{2714} done"), "{row}");
    assert!(!row.contains("cancelled"), "{row}");
}

/// Re-marking an already-done child (second cancel, or a frame for a child
/// that ended before) returns `false` and counts nothing.
#[test]
fn marking_an_already_done_child_counts_nothing() {
    let mut v = ChatView::default();
    start(&mut v, "s");
    assert!(v.mark_subagent_cancelled("s"));
    assert!(!v.mark_subagent_cancelled("s"), "already done");
    assert_eq!(v.subagents_running, 0);
    assert_eq!(
        state(&v, "s"),
        Some((true, false, true, "cancelled".into()))
    );
}

/// Two running children: each one's end frame counts it once; a duplicate
/// frame for the first must not steal the second's count.
#[test]
fn duplicate_end_frame_counts_a_child_once() {
    let mut v = ChatView::default();
    start(&mut v, "a");
    start(&mut v, "b");
    assert_eq!(v.subagents_running, 2);
    end(&mut v, "a", true, false, "done a");
    assert_eq!(v.subagents_running, 1);
    end(&mut v, "a", true, false, "done a");
    assert_eq!(
        v.subagents_running, 1,
        "a duplicate frame must not count the child again"
    );
    end(&mut v, "b", true, false, "done b");
    assert_eq!(v.subagents_running, 0);
}

/// An end frame for a child this view never started keeps the running count
/// (nothing to flip) and still surfaces the defensive marker.
#[test]
fn end_frame_for_an_unknown_child_keeps_the_running_count() {
    let mut v = ChatView::default();
    start(&mut v, "a");
    let before = v.blocks.len();
    end(&mut v, "ghost", true, false, "ghostly");
    assert_eq!(v.blocks.len(), before + 1, "defensive marker emitted");
    assert_eq!(marker_count(&v), 1);
    assert_eq!(v.subagents_running, 1, "nothing flipped, nothing counted");
    assert!(!v.mark_subagent_cancelled("ghost"), "no block to flip");
    assert_eq!(v.subagents_running, 1);
    assert_eq!(marker_count(&v), 2);
    end(&mut v, "a", true, false, "done a");
    assert_eq!(v.subagents_running, 0);
}

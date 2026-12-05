//! ` \u{2715} cancel` clicks on a running subagent row - two-click confirm
//! (`subagent_cancel`): the right-aligned button strip wins over the
//! whole-row enter-view target sharing the row, WITHOUT touching scroll /
//! follow / focus. The first click only ARMS (`CancelSubagentArmed`, the arm
//! names that child on the view in focus); the second click on the same child
//! inside the window returns `CancelSubagent` carrying its `call_id` and
//! spends the arm. The rest of the row still enters the subagent view (the
//! pre-existing row behaviour).

use super::*;
use crate::render::{SUBAGENT_CANCEL_BTN_W, SubagentCancelBtn};
use std::time::Instant;

/// One running subagent (block 0) with the geometry the recorders emit: the
/// whole row is the enter-view target, and the `SUBAGENT_CANCEL_BTN_W`-cell
/// strip at the row's right edge — same screen row — is the cancel button.
fn running_row_and_hits() -> (ChatView, MouseHits, Rect) {
    let mut chat = ChatView::default();
    chat.apply(&SessionEvent::SubagentStart {
        id: "call-1".into(),
        kind: "explore".into(),
        prompt: "dig".into(),
        child_session_id: "c1".into(),
    });
    let body = Rect::new(0, 0, 80, 12);
    let mut hits = empty_hits(body);
    let row = Rect::new(1, 1, 78, 1);
    hits.subagent_btns.push(SubagentBtn {
        block_idx: 0,
        rect: row,
    });
    let btn = Rect::new(
        row.right() - SUBAGENT_CANCEL_BTN_W,
        row.y,
        SUBAGENT_CANCEL_BTN_W,
        1,
    );
    hits.subagent_cancel_btns.push(SubagentCancelBtn {
        call_id: "call-1".into(),
        rect: btn,
        armed: false,
    });
    (chat, hits, btn)
}

/// Interactive state the click must leave alone: scrolled into the history,
/// follow off, no subagent focused.
struct State {
    scroll: u32,
    follow: bool,
    focus: Option<usize>,
}

fn scrolled_away() -> State {
    State {
        scroll: 7,
        follow: false,
        focus: None,
    }
}

#[allow(clippy::too_many_arguments)]
async fn click(
    hits: &MouseHits,
    chat: &mut ChatView,
    st: &mut State,
    subagent_sys: &mut u64,
    column: u16,
    row: u16,
) -> MouseOutcome {
    let mut queue_items: Vec<(i64, String)> = Vec::new();
    let mut queue_scroll = 0u32;
    let store = StubStore::default();
    handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        },
        hits,
        &mut st.scroll,
        &mut st.follow,
        chat,
        &mut st.focus,
        subagent_sys,
        Path::new("."),
        &mut queue_items,
        "s",
        &store,
        &mut queue_scroll,
        &mut vec![], // no pending images
    )
    .await
}

/// The interactive state every cancel click must leave alone: scrolled into
/// the history, follow off, no subagent focused, no cached subagent system
/// tokens, the group fold untouched.
fn assert_view_state_untouched(st: &State, subagent_sys: u64, chat: &ChatView) {
    assert_eq!(st.scroll, 7, "no scroll reset");
    assert!(!st.follow, "follow untouched");
    assert_eq!(st.focus, None, "no ctx-switch into the child view");
    assert_eq!(subagent_sys, 0, "no system-prompt estimate on cancel");
    assert!(!chat.subagents_collapsed, "the group fold is untouched");
}

/// Every cell of the strip - leading blank, `\u{2715}`, trailing blank - only
/// ARMS on the first click: the outcome is `CancelSubagentArmed` (nothing can
/// cancel from one click) and `chat.cancel_arm` names that child with the
/// click time. The click leaves scroll / follow / focus / the cached
/// subagent system tokens untouched even though the whole-row target contains
/// the same cells.
#[tokio::test]
async fn first_click_on_any_strip_cell_arms_and_leaves_view_state_alone() {
    let (mut chat, hits, btn) = running_row_and_hits();
    assert_eq!(btn, Rect::new(69, 1, 10, 1));
    for column in [btn.x, btn.x + 1, btn.right() - 1] {
        let mut st = scrolled_away();
        let mut subagent_sys = 0u64;
        chat.cancel_arm = None;
        let before = Instant::now();
        let outcome = click(&hits, &mut chat, &mut st, &mut subagent_sys, column, btn.y).await;
        assert_eq!(
            outcome,
            MouseOutcome::CancelSubagentArmed,
            "a single click never cancels (column {column})"
        );
        let arm = chat.cancel_arm.clone().expect("the first click arms");
        assert_eq!(arm.call_id, "call-1", "armed on the clicked child");
        assert!(arm.armed_at >= before, "armed_at is the click time");
        assert!(
            crate::subagent_cancel::armed_for(&chat, "call-1"),
            "the recorder paints the armed label"
        );
        assert_view_state_untouched(&st, subagent_sys, &chat);
    }
}

/// The second click on the SAME child inside the window fires: the outcome
/// carries its `call_id`, the arm is spent, the view state is still left
/// alone, and the click after that starts over (arms again). The arm's
/// timestamp is pinned to the click time so the test never races the window.
#[tokio::test]
async fn second_click_on_the_armed_child_fires_and_spends_the_arm() {
    let (mut chat, hits, btn) = running_row_and_hits();
    let mut st = scrolled_away();
    let mut subagent_sys = 0u64;
    let first = click(&hits, &mut chat, &mut st, &mut subagent_sys, btn.x, btn.y).await;
    assert_eq!(first, MouseOutcome::CancelSubagentArmed);
    if let Some(arm) = chat.cancel_arm.as_mut() {
        arm.armed_at = Instant::now();
    }
    let second = click(
        &hits,
        &mut chat,
        &mut st,
        &mut subagent_sys,
        btn.right() - 1,
        btn.y,
    )
    .await;
    assert_eq!(
        second,
        MouseOutcome::CancelSubagent {
            call_id: "call-1".into()
        },
        "the second click on the armed child cancels it"
    );
    assert_eq!(
        chat.cancel_arm, None,
        "the arm is spent by the firing click"
    );
    assert_view_state_untouched(&st, subagent_sys, &chat);

    let third = click(&hits, &mut chat, &mut st, &mut subagent_sys, btn.x, btn.y).await;
    assert_eq!(
        third,
        MouseOutcome::CancelSubagentArmed,
        "after a spent arm the next click arms again"
    );
    assert!(chat.cancel_arm.is_some());
}

/// A click on another child's button while one is armed re-arms on the new
/// child instead of firing (the arm is keyed by `call_id`).
#[tokio::test]
async fn click_on_another_child_re_arms_instead_of_firing() {
    let (mut chat, mut hits, btn) = running_row_and_hits();
    let other = Rect::new(btn.x, btn.y + 1, SUBAGENT_CANCEL_BTN_W, 1);
    hits.subagent_cancel_btns.push(SubagentCancelBtn {
        call_id: "call-2".into(),
        rect: other,
        armed: false,
    });
    let mut st = scrolled_away();
    let mut subagent_sys = 0u64;
    assert_eq!(
        click(&hits, &mut chat, &mut st, &mut subagent_sys, btn.x, btn.y).await,
        MouseOutcome::CancelSubagentArmed
    );
    assert_eq!(
        click(
            &hits,
            &mut chat,
            &mut st,
            &mut subagent_sys,
            other.x,
            other.y
        )
        .await,
        MouseOutcome::CancelSubagentArmed,
        "the arm moves to the other child; nothing fires"
    );
    assert_eq!(
        chat.cancel_arm.as_ref().map(|a| a.call_id.as_str()),
        Some("call-2")
    );
    assert_view_state_untouched(&st, subagent_sys, &chat);
}

/// Inside a focused subagent view the arm is kept on THAT view - the one the
/// renderer reads for the `again?` label - not on the parent, and the focus
/// is left as it was.
#[tokio::test]
async fn click_inside_a_focused_child_arms_the_child_view() {
    let (mut chat, hits, btn) = running_row_and_hits();
    let mut st = State {
        scroll: 0,
        follow: true,
        focus: Some(0),
    };
    let mut subagent_sys = 0u64;
    let outcome = click(&hits, &mut chat, &mut st, &mut subagent_sys, btn.x, btn.y).await;
    assert_eq!(outcome, MouseOutcome::CancelSubagentArmed);
    assert_eq!(chat.cancel_arm, None, "the parent view stays unarmed");
    let Some(crate::chat::ChatBlock::Subagent { view, .. }) = chat.blocks.first() else {
        panic!("block 0 must be the subagent");
    };
    assert_eq!(
        view.cancel_arm.as_ref().map(|a| a.call_id.as_str()),
        Some("call-1"),
        "the focused child view holds the arm"
    );
    assert_eq!(st.focus, Some(0), "the focus is untouched");
    assert_eq!(st.scroll, 0);
    assert!(st.follow);
}

/// The cell just left of the strip is still the row target: clicking it
/// enters the subagent view (scroll reset, follow on, focus set) and returns
/// `None` — the pre-existing row behaviour is unchanged next to the button.
#[tokio::test]
async fn row_cells_outside_the_button_still_enter_the_subagent_view() {
    let (mut chat, hits, btn) = running_row_and_hits();
    let mut st = scrolled_away();
    let mut subagent_sys = 0u64;
    let outcome = click(
        &hits,
        &mut chat,
        &mut st,
        &mut subagent_sys,
        btn.x - 1,
        btn.y,
    )
    .await;
    assert_eq!(outcome, MouseOutcome::None);
    assert_eq!(st.focus, Some(0), "entered the child view");
    assert_eq!(st.scroll, 0);
    assert!(st.follow);
}

/// A row with no cancel button (finished child) behaves exactly as before.
#[tokio::test]
async fn row_without_a_button_enters_the_view_on_every_cell() {
    let (mut chat, mut hits, btn) = running_row_and_hits();
    hits.subagent_cancel_btns.clear();
    let mut st = scrolled_away();
    let mut subagent_sys = 0u64;
    let outcome = click(
        &hits,
        &mut chat,
        &mut st,
        &mut subagent_sys,
        btn.x + 1,
        btn.y,
    )
    .await;
    assert_eq!(outcome, MouseOutcome::None);
    assert_eq!(st.focus, Some(0));
}

/// Only the two cancel-confirm outcomes repaint the body (armed label on the
/// first click, button gone on the second): they are the ones the event loop
/// must re-cache on the click's own loop turn. An ordinary click and the
/// steer submit leave the display cache to the body ticker as before.
#[test]
fn only_the_cancel_confirm_outcomes_repaint_the_body() {
    assert!(outcome_repaints_body(&MouseOutcome::CancelSubagentArmed));
    assert!(outcome_repaints_body(&MouseOutcome::CancelSubagent {
        call_id: "call-1".into(),
    }));
    assert!(!outcome_repaints_body(&MouseOutcome::None));
    assert!(!outcome_repaints_body(&MouseOutcome::SteerSubmit));
}

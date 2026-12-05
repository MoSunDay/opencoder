//! Click tests for the queue-panel fold glyph on the body's bottom border:
//! the hit toggles the TOP-LEVEL `queue_collapsed` flag (never a focused
//! subagent view, unlike header clicks routed through `collapse_view`), wins
//! over the enclosing body rect, and leaves scroll / follow / queue scroll
//! untouched. Split from `mouse_tests.rs` to keep files within the caps.

use super::mouse_helpers::{StubStore, empty_hits};
use crate::app_helpers::*;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use opencoder_session::SessionEvent;
use ratatui::layout::Rect;

fn left_click(col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: col,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

#[allow(clippy::too_many_arguments)]
async fn click(
    event: MouseEvent,
    hits: &crate::render::MouseHits,
    chat: &mut ChatView,
    focus: Option<usize>,
) -> (MouseOutcome, u32, bool, u32) {
    let mut scroll = 4u32;
    let mut follow = false;
    let mut subagent_focus = focus;
    let mut subagent_sys = 0u64;
    let mut queue_items: Vec<(i64, String)> = vec![(2, "later".into())];
    let store = StubStore::default();
    let mut queue_scroll: u32 = 0;
    let outcome = handle_mouse(
        event,
        hits,
        &mut scroll,
        &mut follow,
        chat,
        &mut subagent_focus,
        &mut subagent_sys,
        Path::new("."),
        &mut queue_items,
        "s",
        &store,
        &mut queue_scroll,
        &mut vec![],
    )
    .await;
    (outcome, scroll, follow, queue_scroll)
}

#[tokio::test]
async fn fold_glyph_click_toggles_only_the_top_level_flag() {
    let mut chat = ChatView {
        steer_items: vec![(1, "redirect".into())],
        ..Default::default()
    };
    let body = Rect::new(0, 0, 80, 12);
    // The glyph's three columns sit on the body's bottom border — inside
    // `hits.body` — right after the bottom-left corner.
    let mut hits = empty_hits(body);
    hits.queue_toggle_btn = Some(Rect::new(1, 11, 3, 1));

    let (outcome, scroll, follow, queue_scroll) =
        click(left_click(2, 11), &hits, &mut chat, None).await;
    assert_eq!(outcome, MouseOutcome::None);
    assert!(chat.queue_collapsed, "first click folds the panel");
    assert_eq!(
        (scroll, follow, queue_scroll),
        (4, false, 0),
        "the fold click must not touch scroll / follow / queue scroll"
    );

    click(left_click(3, 11), &hits, &mut chat, None).await;
    assert!(!chat.queue_collapsed, "second click re-expands the panel");

    // One column past the glyph (still on the border row, inside the body)
    // is not a fold click.
    hits.queue_toggle_btn = Some(Rect::new(1, 11, 3, 1));
    click(left_click(4, 11), &hits, &mut chat, None).await;
    assert!(
        !chat.queue_collapsed,
        "clicks outside the 3-column rect are ignored"
    );

    // No registered glyph (nothing pending / plan mode) → no toggle.
    hits.queue_toggle_btn = None;
    click(left_click(2, 11), &hits, &mut chat, None).await;
    assert!(!chat.queue_collapsed);
}

#[tokio::test]
async fn fold_glyph_click_never_flips_a_focused_subagent_view() {
    let mut chat = ChatView {
        steer_items: vec![(1, "parent steer".into())],
        ..Default::default()
    };
    chat.apply(&SessionEvent::SubagentStart {
        id: "s".into(),
        kind: "explore".into(),
        prompt: "p".into(),
        child_session_id: "c".into(),
    });
    let hits = {
        let mut hits = empty_hits(Rect::new(0, 0, 80, 12));
        hits.queue_toggle_btn = Some(Rect::new(1, 11, 3, 1));
        hits
    };

    let (outcome, _, _, _) = click(left_click(1, 11), &hits, &mut chat, Some(0)).await;
    assert_eq!(outcome, MouseOutcome::None);
    assert!(
        chat.queue_collapsed,
        "the fold is top-level UI: the parent flag flips even while a child is focused"
    );
    let child_collapsed = match chat.blocks.first() {
        Some(crate::chat::ChatBlock::Subagent { view, .. }) => view.queue_collapsed,
        _ => panic!("expected the subagent block"),
    };
    assert!(
        !child_collapsed,
        "the focused child view's flag stays untouched"
    );
}

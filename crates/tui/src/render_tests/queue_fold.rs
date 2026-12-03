//! `render()`-level behaviour of the queue-panel fold: `queue_collapsed`
//! hides the panel (no rows, no `queue_panel` hit) while the fold glyph on
//! the body's bottom border stays reachable; with nothing pending, or in plan
//! mode, the glyph (and the panel) are absent regardless of the flag.

use super::*;
use crate::chat::ChatView;

/// One frame through the top-level `render` with the given pending sources,
/// fold flag and plan-edit state; returns the hits recorded for the frame.
#[allow(clippy::too_many_arguments)]
fn draw_frame(
    terminal: &mut Terminal<TestBackend>,
    chat: &ChatView,
    steer_items: &[(i64, String)],
    queue_items: &[(i64, String)],
    queue_collapsed: bool,
    plan_edit_mode: Option<&str>,
) -> MouseHits {
    let mut scroll = 0u32;
    let mut queue_scroll = 0u32;
    let mut hits = MouseHits::default();
    let mut viewport: Option<ViewportCache> = None;
    render(
        terminal,
        chat,
        "",
        0,
        &Line::raw("title"),
        false,
        0,
        0,
        200_000,
        200_000,
        "idle",
        steer_items,
        queue_items,
        queue_collapsed,
        &mut scroll,
        true,
        &mut queue_scroll,
        0,
        0,
        None, // mode_flash
        None,
        None,
        None,
        None, // agent_menu
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        &mut hits,
        &mut viewport,
        false,
        false,
        &[],
        false,
        plan_edit_mode,
        None,
        0,
        0,
        true,
        "act",
        false,
        None,
        None,
    )
    .unwrap();
    hits
}

fn frame_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    (0..buf.area.height)
        .map(|y| row_text(buf, y, buf.area.width))
        .collect::<Vec<_>>()
        .join("\n")
}

fn bottom_border(terminal: &Terminal<TestBackend>, hits: &MouseHits) -> String {
    let buf = terminal.backend().buffer();
    let body = hits.body.expect("body rect recorded");
    row_text(buf, body.bottom() - 1, buf.area.width)
}

#[test]
fn expanded_panel_shows_rows_and_open_glyph() {
    let chat = ChatView::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
    let hits = draw_frame(
        &mut terminal,
        &chat,
        &[],
        &[(1, "queued".into())],
        false,
        None,
    );
    assert!(hits.queue_panel.is_some(), "expanded: panel area recorded");
    assert!(frame_text(&terminal).contains("queued"), "rows visible");
    assert!(
        bottom_border(&terminal, &hits).contains("> [tok cost 0]"),
        "expanded glyph on the body's bottom border"
    );
    assert_eq!(
        hits.queue_toggle_btn,
        Some(Rect::new(1, hits.body.unwrap().bottom() - 1, 3, 1)),
        "hit sits on the body's bottom border after the left corner"
    );
}

#[test]
fn collapsed_panel_hides_rows_but_keeps_fold_glyph_reachable() {
    let chat = ChatView::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
    let hits = draw_frame(
        &mut terminal,
        &chat,
        &[],
        &[(1, "queued".into())],
        true,
        None,
    );
    assert!(hits.queue_panel.is_none(), "folded: no panel area");
    assert!(hits.queue_btns.is_empty(), "folded: no row buttons");
    assert!(!frame_text(&terminal).contains("queued"), "rows hidden");
    let bottom = bottom_border(&terminal, &hits);
    assert!(
        bottom.contains("\u{25b8} [tok cost 0]"),
        "folded marker on the body's bottom border; got: {bottom}"
    );
    // The body grew by the panel's row, so the glyph moved down with it.
    let expanded_hits = draw_frame(
        &mut terminal,
        &chat,
        &[],
        &[(1, "queued".into())],
        false,
        None,
    );
    let body = hits.body.unwrap();
    assert_eq!(
        body.height,
        expanded_hits.body.unwrap().height + 1,
        "folding hands the panel's row back to the body"
    );
    assert_eq!(
        hits.queue_toggle_btn,
        Some(Rect::new(1, body.bottom() - 1, 3, 1))
    );
}

#[test]
fn no_pending_or_plan_mode_hides_glyph_and_panel() {
    let chat = ChatView::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
    // Nothing pending: the flag is irrelevant (even stale-true).
    let hits = draw_frame(&mut terminal, &chat, &[], &[], true, None);
    assert!(hits.queue_panel.is_none() && hits.queue_toggle_btn.is_none());
    assert!(bottom_border(&terminal, &hits).contains("[tok cost 0]"));
    assert!(!bottom_border(&terminal, &hits).contains("> ["));
    // Plan mode hides both the panel and the glyph while items are pending
    // (the body block itself is not rendered in plan mode).
    let hits = draw_frame(
        &mut terminal,
        &chat,
        &[],
        &[(1, "queued".into())],
        false,
        Some("edit plan"),
    );
    assert!(hits.queue_panel.is_none() && hits.queue_toggle_btn.is_none());
    assert!(
        hits.body.is_none(),
        "plan mode owns the frame: no body block"
    );
    let text = frame_text(&terminal);
    assert!(!text.contains("queued"));
    assert!(
        !text.contains("tok cost") && !text.contains("\u{25b8} ["),
        "no fold glyph and no tok corner in plan mode; got: {text}"
    );
}

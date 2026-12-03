//! ` ✕ cancel ` buttons on running subagent rows: `record_subagent_cancel_hits`
//! maps each visible RUNNING row to a right-aligned, `SUBAGENT_CANCEL_BTN_W`-
//! cell strip on that row's screen row (keyed by the child's `call_id`),
//! `render_body` paints the label over exactly those rects, and finished /
//! cancelled rows, collapsed groups, rows outside the viewport and narrow
//! bodies carry neither glyph nor rect.

use super::*;
use crate::chat::ChatView;
use opencoder_session::SessionEvent;
use ratatui::Terminal;

pub(super) fn start(v: &mut ChatView, id: &str) {
    v.apply(&SessionEvent::SubagentStart {
        id: id.into(),
        kind: "explore".into(),
        prompt: format!("dig {id}"),
        child_session_id: format!("c-{id}"),
    });
}

pub(super) fn finish(v: &mut ChatView, id: &str, cancelled: bool) {
    v.apply(&SessionEvent::SubagentEnd {
        id: id.into(),
        ok: !cancelled,
        cancelled,
        summary: String::new(),
    });
}

/// Three expanded subagent rows: `s1` running, `s2` done, `s3` cancelled.
pub(super) fn running_done_cancelled() -> ChatView {
    let mut v = ChatView::default();
    start(&mut v, "s1");
    start(&mut v, "s2");
    finish(&mut v, "s2", false);
    start(&mut v, "s3");
    finish(&mut v, "s3", true);
    v
}

/// Recorder-level targets for a 40-wide body whose top-left inner corner is
/// (1, 2) and whose viewport shows `visible_h` rows. The fixtures below are
/// `pub(super)` because the armed-label tests (`subagent_cancel_armed`) share
/// them.
pub(super) fn cancel_hits(
    v: &ChatView,
    text_w: u16,
    scroll_y: usize,
    visible_h: usize,
) -> Vec<SubagentCancelBtn> {
    let cache = ViewportCache::build(v, text_w, 0, 0);
    let mut out = Vec::new();
    hit_records::record_subagent_cancel_hits(
        v, &cache, text_w, scroll_y, visible_h, 1, 2, &mut out,
    );
    out
}

pub(super) fn full_frame(
    v: &ChatView,
    width: u16,
    hits: &mut MouseHits,
) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
    let mut scroll = 0u32;
    let mut queue_scroll = 0u32;
    let mut viewport: Option<ViewportCache> = None;
    render(
        &mut terminal,
        v,
        "",
        0,
        &Line::raw("title"),
        false,
        0,
        0,
        200_000,
        200_000,
        "idle",
        &[],
        &[],
        false,
        &mut scroll,
        true,
        &mut queue_scroll,
        0,
        0,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        hits,
        &mut viewport,
        false,
        false,
        &[],
        false,
        None,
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
    terminal.backend().buffer().clone()
}

pub(super) fn cell(buf: &ratatui::buffer::Buffer, x: u16, y: u16) -> String {
    buf.cell((x, y))
        .map(|c| c.symbol().to_string())
        .unwrap_or_default()
}

fn row_of(buf: &ratatui::buffer::Buffer, needle: &str) -> Option<u16> {
    let w = buf.area.width;
    (0..buf.area.height).find(|&y| row_text(buf, y, w).contains(needle))
}

pub(super) fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
    (0..buf.area.height)
        .map(|y| row_text(buf, y, buf.area.width))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn glyph_count(buf: &ratatui::buffer::Buffer) -> usize {
    (0..buf.area.height)
        .map(|y| row_text(buf, y, buf.area.width).matches('\u{2715}').count())
        .sum()
}

/// The label must fill its rect exactly: that is what lets the overlay
/// paragraph overwrite every cell of the strip.
#[test]
fn label_display_width_equals_the_rect_width() {
    let w: usize = SUBAGENT_CANCEL_BTN_LABEL
        .chars()
        .map(crate::composer::char_width)
        .sum();
    assert_eq!(w as u16, SUBAGENT_CANCEL_BTN_W);
    assert_eq!(SUBAGENT_CANCEL_BTN_LABEL.trim(), "\u{2715} cancel");
}

/// Only the running row gets a target: it ends flush with the body's right
/// text edge (the whole-row target's right edge), sits on the running row's
/// screen row, and carries that child's call_id.
#[test]
fn running_row_gets_a_right_aligned_target_finished_and_cancelled_rows_none() {
    let v = running_done_cancelled();
    let rows = {
        let cache = ViewportCache::build(&v, 40, 0, 0);
        let mut out = Vec::new();
        hit_records::record_subagent_hits(&v, &cache, 40, 0, 10, 1, 2, &mut out);
        out
    };
    assert_eq!(rows.len(), 3, "expanded: one row target per subagent");
    let btns = cancel_hits(&v, 40, 0, 10);
    assert_eq!(
        btns.len(),
        1,
        "only the running row carries a cancel button"
    );
    assert_eq!(btns[0].call_id, "s1");
    assert_eq!(btns[0].rect, Rect::new(31, 3, SUBAGENT_CANCEL_BTN_W, 1));
    assert_eq!(
        btns[0].rect.y, rows[0].rect.y,
        "same screen row as the row target"
    );
    assert_eq!(btns[0].rect.right(), rows[0].rect.right(), "flush right");
    assert!(in_rect(btns[0].rect, 31, 3) && in_rect(btns[0].rect, 40, 3));
    assert!(
        !in_rect(btns[0].rect, 30, 3),
        "cell left of the strip is plain row"
    );
    assert!(
        !in_rect(btns[0].rect, 35, 4),
        "the done row below is not a target"
    );
}

/// Two running rows (with a finished one between them) get one target each,
/// carrying their own call_ids, on their own rows.
#[test]
fn two_running_rows_carry_their_own_call_ids() {
    let mut v = ChatView::default();
    start(&mut v, "s1");
    start(&mut v, "s2");
    finish(&mut v, "s2", false);
    start(&mut v, "s3");
    let btns = cancel_hits(&v, 40, 0, 10);
    assert_eq!(
        btns.iter().map(|b| b.call_id.as_str()).collect::<Vec<_>>(),
        vec!["s1", "s3"]
    );
    assert_eq!(btns[0].rect.y, 3, "row 1 (below the group header)");
    // Each strip sits on its own row target's screen row (rows wrap at this
    // width, so read the rows from the whole-row recorder).
    let rows = {
        let cache = ViewportCache::build(&v, 40, 0, 0);
        let mut out = Vec::new();
        hit_records::record_subagent_hits(&v, &cache, 40, 0, 10, 1, 2, &mut out);
        out
    };
    assert_eq!(btns[0].rect.y, rows[0].rect.y, "s1's row");
    assert_eq!(
        btns[1].rect.y, rows[2].rect.y,
        "s3's row (s2's done row between)"
    );
    assert!(btns[1].rect.y > rows[1].rect.y);
    assert_eq!(btns[0].rect.x, btns[1].rect.x);
    assert!(
        btns.iter().all(|b| !b.armed),
        "nothing armed by default: both buttons paint the plain label"
    );
}

/// Collapsed groups render no rows, so no button; scrolling moves the strip
/// with its row and drops it once the row leaves the viewport — including
/// when the viewport is too short to show the row.
#[test]
fn collapsed_group_and_rows_outside_the_viewport_record_nothing() {
    let mut collapsed = running_done_cancelled();
    collapsed.subagents_collapsed = true;
    assert!(cancel_hits(&collapsed, 40, 0, 10).is_empty(), "collapsed");

    let mut v = ChatView::default();
    start(&mut v, "s1");
    let moved = cancel_hits(&v, 40, 1, 10);
    assert_eq!(moved.len(), 1, "the row is still on screen");
    assert_eq!(
        moved[0].rect,
        Rect::new(31, 2, SUBAGENT_CANCEL_BTN_W, 1),
        "moved up to y0"
    );
    assert!(cancel_hits(&v, 40, 2, 10).is_empty(), "scrolled out above");
    assert!(
        cancel_hits(&v, 40, 0, 1).is_empty(),
        "viewport ends on the group header"
    );
    assert_eq!(cancel_hits(&v, 40, 0, 2).len(), 1, "one more row shows it");
}

/// Narrow bodies: below `SUBAGENT_CANCEL_MIN_TEXT_W` nothing is recorded (the
/// strip would leave no readable row text); at the threshold it is.
#[test]
fn narrow_body_records_nothing_below_the_minimum_width() {
    let mut v = ChatView::default();
    start(&mut v, "s1");
    assert!(cancel_hits(&v, SUBAGENT_CANCEL_MIN_TEXT_W - 1, 0, 10).is_empty());
    let btns = cancel_hits(&v, SUBAGENT_CANCEL_MIN_TEXT_W, 0, 10);
    assert_eq!(btns.len(), 1);
    assert_eq!(
        btns[0].rect.x + btns[0].rect.width,
        1 + SUBAGENT_CANCEL_MIN_TEXT_W
    );
}

/// Full frame: the running row's right edge holds the painted label, cell
/// for cell, inside the recorded rect; the done and cancelled rows show no
/// glyph; the row text left of the strip is still the row's own.
#[test]
fn full_frame_paints_the_label_inside_the_recorded_rect() {
    let mut hits = MouseHits::default();
    let buf = full_frame(&running_done_cancelled(), 60, &mut hits);
    let text = buffer_text(&buf);
    assert!(text.contains("> subagents"), "{text}");
    assert_eq!(
        hits.subagent_btns.len(),
        3,
        "precondition: all three rows visible"
    );
    assert_eq!(hits.subagent_cancel_btns.len(), 1, "{text}");
    let btn = &hits.subagent_cancel_btns[0];
    assert_eq!(btn.call_id, "s1");
    assert_eq!(btn.rect.width, SUBAGENT_CANCEL_BTN_W);
    assert_eq!(btn.rect.height, 1);
    let row = hits.subagent_btns[0].rect;
    assert_eq!(
        btn.rect.y, row.y,
        "on the running row (the first subagent row)"
    );
    assert_eq!(
        btn.rect.right(),
        row.right(),
        "flush with the right text edge"
    );
    assert_eq!(row_of(&buf, "running"), Some(btn.rect.y));
    let painted: String = (btn.rect.x..btn.rect.right())
        .map(|x| cell(&buf, x, btn.rect.y))
        .collect();
    assert_eq!(
        painted, SUBAGENT_CANCEL_BTN_LABEL,
        "every rect cell is the label"
    );
    assert_eq!(
        glyph_count(&buf),
        1,
        "no glyph on the done / cancelled rows"
    );
    assert!(
        row_text(&buf, btn.rect.y, btn.rect.x).contains("subagent [explore] dig s1"),
        "row text survives left of the strip"
    );
    // The scrollbar column (one past the text edge) is not part of the strip.
    assert_ne!(cell(&buf, btn.rect.right(), btn.rect.y), "\u{2715}");
}

/// Re-rendering into the SAME hits after the child finished drops the stale
/// target (the event loop reuses one `MouseHits` across frames).
#[test]
fn full_frame_drops_the_target_once_the_child_finished() {
    let mut hits = MouseHits::default();
    let _ = full_frame(&running_done_cancelled(), 60, &mut hits);
    assert_eq!(hits.subagent_cancel_btns.len(), 1);
    let mut v = running_done_cancelled();
    finish(&mut v, "s1", false);
    let buf = full_frame(&v, 60, &mut hits);
    assert!(hits.subagent_cancel_btns.is_empty(), "no stale target");
    assert_eq!(glyph_count(&buf), 0, "no stale glyph");
}

/// Full frame at a width whose text area is below the minimum: the rows still
/// render, but neither glyph nor target exists.
#[test]
fn full_frame_narrow_body_has_no_button() {
    let mut hits = MouseHits::default();
    let buf = full_frame(&running_done_cancelled(), 24, &mut hits);
    let text = buffer_text(&buf);
    assert!(text.contains("running"), "{text}");
    assert!(!hits.subagent_btns.is_empty(), "row targets still exist");
    assert!(hits.subagent_cancel_btns.is_empty(), "{text}");
    assert_eq!(glyph_count(&buf), 0, "{text}");
}

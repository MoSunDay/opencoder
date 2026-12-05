//! The ARMED shape of the ` \u{2715} cancel` button (first click of the two-click
//! confirm, `subagent_cancel`): `record_subagent_cancel_hits` flags exactly
//! the running row whose child holds a LIVE arm, the rect stays the
//! `SUBAGENT_CANCEL_BTN_W`-cell strip (the ` \u{2715} again?` label is a swap,
//! never a wider target), and `render_body` paints the armed label over that
//! same rect while every other row is unchanged. Fixtures are shared with
//! `subagent_cancel_btn`.

use super::subagent_cancel_btn::{
    buffer_text, cancel_hits, cell, finish, full_frame, glyph_count, running_done_cancelled, start,
};
use super::*;
use crate::chat::ChatView;
use std::time::{Duration, Instant};

/// Arm the first click on `id` at `armed_at` (what `handle_cancel_click`
/// stores on the view: a monotonic `Instant`).
fn arm(v: &mut ChatView, id: &str, armed_at: Instant) {
    v.cancel_arm = Some(crate::subagent_cancel::CancelArm {
        call_id: id.into(),
        armed_at,
    });
}

/// The armed label must fill the very same rect as the plain one, so the
/// overlay keeps overwriting every cell of the strip.
#[test]
fn armed_label_display_width_equals_the_rect_width() {
    let w: usize = SUBAGENT_CANCEL_BTN_LABEL_ARMED
        .chars()
        .map(crate::composer::char_width)
        .sum();
    assert_eq!(w as u16, SUBAGENT_CANCEL_BTN_W);
    assert_eq!(SUBAGENT_CANCEL_BTN_LABEL_ARMED.trim(), "\u{2715} again?");
}

/// A live arm on the running child marks ITS button `armed` and changes
/// nothing else: same rect (still `SUBAGENT_CANCEL_BTN_W` wide - the armed
/// label never widens the hit strip), same call_id. A lapsed arm is not
/// armed, an arm naming a finished child arms nothing, and with two running
/// rows only the armed child's button is.
#[test]
fn live_arm_marks_only_that_running_row_without_widening_the_strip() {
    let unarmed = cancel_hits(&running_done_cancelled(), 40, 0, 10);
    assert!(!unarmed[0].armed);

    let now = Instant::now();
    let mut v = running_done_cancelled();
    arm(&mut v, "s1", now);
    let btns = cancel_hits(&v, 40, 0, 10);
    assert_eq!(btns.len(), 1, "only the running row carries a button");
    assert!(btns[0].armed, "the armed child's button is armed");
    assert_eq!(btns[0].call_id, "s1");
    assert_eq!(
        btns[0].rect, unarmed[0].rect,
        "same rect as the plain label - width stays 10"
    );
    assert_eq!(btns[0].rect.width, SUBAGENT_CANCEL_BTN_W);

    // A lapsed arm (older than the window) reads as unarmed again.
    arm(
        &mut v,
        "s1",
        now - Duration::from_millis(crate::subagent_cancel::SUBAGENT_CANCEL_ARM_MS + 1),
    );
    assert!(!cancel_hits(&v, 40, 0, 10)[0].armed, "lapsed arm");

    // Two running rows around a finished one: only the armed child's button
    // carries the flag; an arm naming the finished child arms nothing.
    let mut two = ChatView::default();
    start(&mut two, "s1");
    start(&mut two, "s2");
    finish(&mut two, "s2", false);
    start(&mut two, "s3");
    arm(&mut two, "s3", now);
    let btns = cancel_hits(&two, 40, 0, 10);
    assert_eq!(
        btns.iter()
            .map(|b| (b.call_id.as_str(), b.armed))
            .collect::<Vec<_>>(),
        vec![("s1", false), ("s3", true)]
    );
    assert!(btns.iter().all(|b| b.rect.width == SUBAGENT_CANCEL_BTN_W));
    arm(&mut two, "s2", now);
    assert!(cancel_hits(&two, 40, 0, 10).iter().all(|b| !b.armed));
}

/// Full frame with a live arm: the running row paints the armed label over
/// exactly the recorded rect (still 10 cells), the done / cancelled rows stay
/// glyph-free, and the plain `cancel` label is gone.
#[test]
fn full_frame_paints_the_armed_label_inside_the_same_rect() {
    let mut hits = MouseHits::default();
    let mut v = running_done_cancelled();
    arm(&mut v, "s1", Instant::now());
    let buf = full_frame(&v, 60, &mut hits);
    assert_eq!(hits.subagent_cancel_btns.len(), 1);
    let btn = &hits.subagent_cancel_btns[0];
    assert!(btn.armed);
    assert_eq!(btn.rect.width, SUBAGENT_CANCEL_BTN_W, "no wider target");
    let painted: String = (btn.rect.x..btn.rect.right())
        .map(|x| cell(&buf, x, btn.rect.y))
        .collect();
    assert_eq!(
        painted, SUBAGENT_CANCEL_BTN_LABEL_ARMED,
        "every rect cell is the armed label"
    );
    assert_eq!(btn.rect.width as usize, painted.chars().count());
    let text = buffer_text(&buf);
    assert!(text.contains("again?"), "{text}");
    assert!(!text.contains("cancel "), "the plain label is gone: {text}");
    assert_eq!(
        glyph_count(&buf),
        1,
        "no glyph on the done / cancelled rows"
    );
    assert_ne!(cell(&buf, btn.rect.right(), btn.rect.y), "\u{2715}");
}

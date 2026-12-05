//! Two-click confirm for the ` \u{2715} cancel ` subagent row button. The first
//! click ARMS the button (its label flips to ` \u{2715} again? `, the status line
//! asks for a second click); a second click on the SAME child inside
//! `SUBAGENT_CANCEL_ARM_MS` FIRES the hard-cancel. Any other click (another
//! child, or the same one after the window) re-arms instead of firing, so
//! a stray click can never stop a child. The arm is pure, transient view
//! state (`ChatView::cancel_arm`, never persisted); the firing side
//! (`app_loop_actions::after_mouse_outcome`) marks the row done right away
//! instead of waiting for the real `SubagentEnd{cancelled}` frame.
//!
//! The arm window is measured on the monotonic clock (`Instant`), never on
//! wall-clock time: the "click again" prompt that advertises it counts anim
//! ticks, so a wall-clock step (NTP adjustment, a suspended machine
//! resuming) would otherwise lapse or stretch the window while the prompt
//! stays up — or keep ` \u{2715} again? ` armed after the prompt is gone.

use std::time::{Duration, Instant};

use crate::chat::ChatView;

/// Lifetime of the armed state, in milliseconds: the same 1.5 s the
/// "click again" status flash lives: `MODE_FLASH_TICKS` (15, `frame.rs`) x
/// `ANIM_TICK_MS` (100, `app_loop.rs`). Prompt and arm window lapse together.
pub(crate) const SUBAGENT_CANCEL_ARM_MS: u64 = 1_500;

/// The armed button: which child's ` \u{2715} ` was clicked first, and when
/// (monotonic `Instant`). `pub` only because it is the type of the public
/// `ChatView::cancel_arm` field; everything that reads or writes it is
/// crate-internal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelArm {
    pub call_id: String,
    pub armed_at: Instant,
}

/// Result of routing a ` \u{2715} ` click through the arm state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CancelClick {
    /// First click (or a lapsed / foreign arm): armed, nothing fires.
    Armed,
    /// Second click on the armed child inside the window: fire the cancel.
    Fire,
}

/// The arm window as a duration (what [`within_window`] compares against).
fn arm_window() -> Duration {
    Duration::from_millis(SUBAGENT_CANCEL_ARM_MS)
}

/// Whether an arm set at `armed_at` is still live at `now` (monotonic clock,
/// see the module docs). Saturating: a reading that somehow precedes the
/// arm counts as live rather than panicking the UI thread — it can only
/// mean the clocks disagree, never that the user waited out the window.
fn within_window(armed_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(armed_at) <= arm_window()
}

/// Route a click on `call_id`'s cancel button. Fires only when the current
/// arm names that child AND is still inside the window (the arm is cleared
/// then); otherwise (re)arms on that child and reports `Armed`. Pure state
/// transition on `chat.cancel_arm`.
pub(crate) fn handle_cancel_click(chat: &mut ChatView, call_id: &str, now: Instant) -> CancelClick {
    if armed_at(chat, call_id, now) {
        chat.cancel_arm = None;
        return CancelClick::Fire;
    }
    chat.cancel_arm = Some(CancelArm {
        call_id: call_id.to_string(),
        armed_at: now,
    });
    CancelClick::Armed
}

/// Whether `call_id`'s button currently renders its armed label: the arm
/// names that child AND is still inside the window. An arm left behind by a
/// single click lapses together with its flash instead of painting
/// ` \u{2715} again? ` forever (the next click simply re-arms).
pub(crate) fn armed_for(chat: &ChatView, call_id: &str) -> bool {
    armed_at(chat, call_id, Instant::now())
}

fn armed_at(chat: &ChatView, call_id: &str, now: Instant) -> bool {
    chat.cancel_arm
        .as_ref()
        .is_some_and(|arm| arm.call_id == call_id && within_window(arm.armed_at, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `base + ms`, the test's injected clock: every click is stamped with
    /// an explicit `Instant`, so no test reads the real clock or sleeps.
    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    fn arm(chat: &mut ChatView, call_id: &str, armed_at: Instant) {
        chat.cancel_arm = Some(CancelArm {
            call_id: call_id.into(),
            armed_at,
        });
    }

    /// The very first click arms on the clicked child at the click time and
    /// reports `Armed`: nothing can fire from a single click.
    #[test]
    fn first_click_arms_and_reports_armed() {
        let mut chat = ChatView::default();
        let t0 = Instant::now();
        assert_eq!(handle_cancel_click(&mut chat, "c1", t0), CancelClick::Armed);
        assert_eq!(
            chat.cancel_arm,
            Some(CancelArm {
                call_id: "c1".into(),
                armed_at: t0,
            })
        );
        assert!(armed_at(&chat, "c1", t0));
    }

    /// A second click on the same child, up to and including the last
    /// millisecond of the window, fires and clears the arm; the click
    /// after that starts over (arms again).
    #[test]
    fn second_click_on_the_same_child_inside_the_window_fires_and_clears() {
        let mut chat = ChatView::default();
        let t0 = Instant::now();
        handle_cancel_click(&mut chat, "c1", t0);
        let again = at(t0, SUBAGENT_CANCEL_ARM_MS);
        assert_eq!(
            handle_cancel_click(&mut chat, "c1", again),
            CancelClick::Fire
        );
        assert_eq!(chat.cancel_arm, None, "the arm is spent");
        assert!(!armed_at(&chat, "c1", again));
        assert_eq!(
            handle_cancel_click(&mut chat, "c1", again + Duration::from_millis(1)),
            CancelClick::Armed
        );
    }

    /// Clicking another child's button never fires: the arm moves to that
    /// child, and the previously armed one is no longer armed.
    #[test]
    fn clicking_another_child_re_arms_on_it() {
        let mut chat = ChatView::default();
        let t0 = Instant::now();
        handle_cancel_click(&mut chat, "c1", t0);
        assert_eq!(
            handle_cancel_click(&mut chat, "c2", at(t0, 100)),
            CancelClick::Armed
        );
        assert_eq!(
            chat.cancel_arm,
            Some(CancelArm {
                call_id: "c2".into(),
                armed_at: at(t0, 100),
            })
        );
        assert!(!armed_at(&chat, "c1", at(t0, 100)));
        assert_eq!(
            handle_cancel_click(&mut chat, "c1", at(t0, 200)),
            CancelClick::Armed
        );
    }

    /// A click after the window re-arms (fresh `armed_at`) instead of
    /// firing; only the click that follows inside the new window fires.
    #[test]
    fn expired_arm_re_arms_instead_of_firing() {
        let mut chat = ChatView::default();
        let t0 = Instant::now();
        handle_cancel_click(&mut chat, "c1", t0);
        let late = at(t0, SUBAGENT_CANCEL_ARM_MS + 1);
        assert_eq!(
            handle_cancel_click(&mut chat, "c1", late),
            CancelClick::Armed
        );
        assert_eq!(
            chat.cancel_arm,
            Some(CancelArm {
                call_id: "c1".into(),
                armed_at: late,
            })
        );
        assert_eq!(
            handle_cancel_click(&mut chat, "c1", late + Duration::from_millis(1)),
            CancelClick::Fire
        );
    }

    /// `armed_for` (what the renderer reads) mirrors the arm of THAT child
    /// only, and a lapsed arm no longer reads as armed.
    #[test]
    fn armed_for_tracks_the_live_arm_of_that_child_only() {
        let mut chat = ChatView::default();
        assert!(!armed_for(&chat, "c1"), "nothing armed by default");
        let now = Instant::now();
        arm(&mut chat, "c1", now);
        assert!(armed_for(&chat, "c1"));
        assert!(!armed_for(&chat, "c2"), "another child is unarmed");
        arm(
            &mut chat,
            "c1",
            now - Duration::from_millis(SUBAGENT_CANCEL_ARM_MS + 1),
        );
        assert!(!armed_for(&chat, "c1"), "a lapsed arm is not armed");
    }

    /// Edges of the monotonic window comparison: the arm is live the
    /// instant it is set and through its last millisecond, lapsed one
    /// millisecond later, and an inverted reading (the clock somehow behind
    /// the arm) counts as live instead of panicking the UI thread.
    #[test]
    fn window_is_live_through_its_last_millisecond_and_never_panics() {
        let t0 = Instant::now();
        assert!(within_window(t0, t0), "live the instant it is set");
        assert!(within_window(t0, at(t0, SUBAGENT_CANCEL_ARM_MS)));
        assert!(!within_window(t0, at(t0, SUBAGENT_CANCEL_ARM_MS + 1)));
        assert!(
            within_window(t0, t0 - Duration::from_millis(1)),
            "an inverted reading is live, never a panic"
        );
    }
}

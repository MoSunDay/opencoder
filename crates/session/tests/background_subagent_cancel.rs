//! End-to-end contract of the cancel / interrupt paths of a detached
//! (`"background": true`) subagent: the child is stopped while the parent
//! is parked on the background wait, and its terminal frame, the injected
//! result and the parent's `Done` still arrive in that order.
//!
//! The delivery contract itself (dispatch, park, injection, `Done`) lives in
//! `background_subagent_delivery.rs`; both consume the shared harness in
//! `common::background`.

mod common;

use common::background::*;
use opencoder_core::Role;
use opencoder_session::SessionEvent;
use opencoder_store::SubagentStatus;

/// The UI's cancel button on a running background row: the child's hard
/// token fires, the child stops at its next check-point and its own
/// cancelled exit emits `SubagentEnd`; the failed result ("cancelled") is
/// injected verbatim as the notification body, answered, and the run ends
/// normally with `Done`.
#[tokio::test]
async fn steer_child_cancel_terminates_a_background_subagent_and_its_result_is_injected() {
    let (events, messages, tasks, cancel) =
        run_interrupted_background(config(), false, Interrupt::ChildCancel).await;

    assert_terminal_frame_then_injection_then_done(&events);
    // The child's own terminal frame (worded by the body's cancelled exit),
    // not a synthesized one: the channel was not saturated.
    assert_eq!(
        terminal_frames(&events, TASK_CALL_ID),
        vec![(false, true, "cancelled".to_string())]
    );

    let notes = notification_bodies(&messages);
    assert_eq!(notes.len(), 1, "exactly one notification");
    assert_eq!(
        notes[0], "cancelled",
        "the body is the child's failed result text, nothing else"
    );
    let last = messages.last().unwrap();
    assert_eq!(last.role, Role::Assistant);
    assert!(
        last.text().contains("final answer"),
        "the model answered the notification, got {:?}",
        last.text()
    );

    // A child cancel is not a hard abort of the parent, and the task row is
    // terminal (the body's cancelled exit records it as Failed).
    assert!(!cancel.is_cancelled(), "the parent's cancel stays intact");
    assert_eq!(tasks.len(), 1);
    assert!(matches!(tasks[0].status, SubagentStatus::Failed));
}

/// The parent's turn-level interrupt while a background child runs: the
/// supervisor forwards it to the child's own turn token, which only
/// interrupts the child's current tool call -- the child may keep working.
/// A child that does (back to the gate) outlives the grace window and is
/// force-cancelled: `SubagentEnd { cancelled }` then the result
/// "turn interrupted" (the notification body, verbatim) are delivered, and
/// the run still completes with `Done`.
#[tokio::test]
async fn parent_turn_cancel_terminates_a_background_subagent_with_turn_interrupted() {
    let (events, messages, tasks, cancel) =
        run_interrupted_background(wedged_child_config(), true, Interrupt::TurnCancel).await;

    assert_terminal_frame_then_injection_then_done(&events);
    // The interrupt reached the child (its gate call ended with the
    // turn-level error, forwarded as a child frame) before the grace window
    // expired and the force-cancel fallback emitted the terminal frame.
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            SessionEvent::SubagentChild { ev, .. }
                if matches!(&**ev, SessionEvent::ToolEnd { output, is_error: true, .. } if output == "turn interrupted")
        )),
        "the child's interrupted tool call must be forwarded"
    );
    assert_eq!(
        terminal_frames(&events, TASK_CALL_ID),
        vec![(false, true, "(cancelled)".to_string())]
    );

    let notes = notification_bodies(&messages);
    assert_eq!(notes.len(), 1, "exactly one notification");
    assert_eq!(
        notes[0], "turn interrupted",
        "the body is the child's result text, nothing else"
    );
    let last = messages.last().unwrap();
    assert_eq!(last.role, Role::Assistant);
    assert!(
        last.text().contains("final answer"),
        "the model answered the notification, got {:?}",
        last.text()
    );

    // A turn interrupt is not a hard abort, and the wedged task row is
    // Cancelled by the force-cancel fallback.
    assert!(!cancel.is_cancelled(), "the parent's cancel stays intact");
    assert_eq!(tasks.len(), 1);
    assert!(matches!(tasks[0].status, SubagentStatus::Cancelled));
}

/// The parent's turn-level interrupt while a background child runs, when the
/// child does NOT absorb it: the supervisor forwards the interrupt to the
/// child's own turn token, the child's gate call ends with "turn interrupted"
/// (forwarded as a child frame), and -- unlike the wedged case above -- the
/// child's next turn reports its findings and stops, inside the grace
/// window. No force-cancel runs: the only terminal frame is the child's own
/// normal-completion exit (`ok`, not cancelled, tool count + findings as the
/// summary), the injected result carries the findings as its body (a
/// completed result, not the interrupt error), the model answers it, and
/// the run ends normally with `Done`.
#[tokio::test]
async fn parent_turn_cancel_within_the_grace_window_lets_the_child_finish() {
    let (events, messages, tasks, cancel) =
        run_interrupted_background(wedged_child_config(), false, Interrupt::TurnCancel).await;

    assert_terminal_frame_then_injection_then_done(&events);
    // The interrupt reached the child: its gate call ended with the
    // turn-level error, forwarded as a child frame ...
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            SessionEvent::SubagentChild { ev, .. }
                if matches!(&**ev, SessionEvent::ToolEnd { output, is_error: true, .. } if output == "turn interrupted")
        )),
        "the child's interrupted tool call must be forwarded"
    );
    // ... and the child then finished by itself inside the grace window: its
    // report was streamed, and the one terminal frame is the body's
    // normal-completion exit (one tool call, its findings as the summary),
    // not the force-cancel fallback's "(cancelled)".
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            SessionEvent::SubagentChild { ev, .. }
                if matches!(&**ev, SessionEvent::TextDelta(t) if t == CHILD_FINDINGS)
        )),
        "the child's report after the interrupt must be forwarded"
    );
    assert_eq!(
        terminal_frames(&events, TASK_CALL_ID),
        vec![(true, false, format!("(1 tool calls) {CHILD_FINDINGS}"))]
    );

    let notes = notification_bodies(&messages);
    assert_eq!(notes.len(), 1, "exactly one notification");
    assert_eq!(
        notes[0], CHILD_FINDINGS,
        "the body is the child's findings, nothing else"
    );
    assert!(
        !notes[0].contains("turn interrupted"),
        "the result is the child's findings, not the interrupt error: {:?}",
        notes[0]
    );
    let last = messages.last().unwrap();
    assert_eq!(last.role, Role::Assistant);
    assert!(
        last.text().contains("final answer"),
        "the model answered the notification, got {:?}",
        last.text()
    );

    // A turn interrupt is not a hard abort, and the task row is Completed
    // by the child's own normal exit.
    assert!(!cancel.is_cancelled(), "the parent's cancel stays intact");
    assert_eq!(tasks.len(), 1);
    assert!(matches!(tasks[0].status, SubagentStatus::Completed));
}

//! `after_mouse_outcome` - the mouse arm's outcome dispatch of the two-click
//! cancel confirm: `CancelSubagentArmed` (first click) only flashes the
//! click-again prompt; `CancelSubagent` (second click) spends the arm, fires
//! exactly that child's registered hard-cancel token, marks its row done
//! (`cancelled`) right away and counts it like the real `SubagentEnd` frame
//! (which then must not count it a second time); an unknown child only
//! flashes; `SteerSubmit` still runs the steer-click flow; `None` is a no-op.
//! Both clicks of the confirm repaint the row's button, so each also marks
//! the loop's body dirty (`body_refresh_pending`) on the click itself - the
//! label is painted from the cached display copy, which would otherwise
//! lag up to one 333 ms body tick behind the click.

use super::*;
use crate::app_helpers::MouseOutcome;
use crate::chat::{ChatBlock, ChatView};
use crate::subagent_cancel::{CancelArm, SUBAGENT_CANCEL_ARM_MS};
use crate::worker::ChildRuntimeHandles;
use opencoder_session::SessionEvent;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Child runtime whose cancel registry holds one live token per call_id;
/// returns the tokens in the same order for assertions.
fn runtime_with_children(ids: &[&str]) -> (ChildRuntimeHandles, Vec<CancellationToken>) {
    let mut cancels = HashMap::new();
    let tokens = ids
        .iter()
        .map(|id| {
            let token = CancellationToken::new();
            cancels.insert((*id).to_string(), token.clone());
            token
        })
        .collect();
    (
        ChildRuntimeHandles {
            cancels: Arc::new(Mutex::new(cancels)),
            turn_cancels: Arc::new(Mutex::new(HashMap::new())),
            steer_gates: Arc::new(Mutex::new(HashMap::new())),
            model_switches: Default::default(),
        },
        tokens,
    )
}

fn fresh_turn_cancel() -> Arc<Mutex<CancellationToken>> {
    Arc::new(Mutex::new(CancellationToken::new()))
}

#[allow(clippy::too_many_arguments)]
async fn dispatch(
    outcome: MouseOutcome,
    cmd_tx: &mpsc::Sender<UiCmd>,
    chat: &mut ChatView,
    child_runtime: &ChildRuntimeHandles,
    body_pending: &mut bool,
) -> Option<(String, u32)> {
    let mut cancel = CancellationToken::new();
    let mut turn_gen = 0u64;
    let mut running = true;
    let mut follow = false;
    let mut mode_flash = None;
    let turn_cancel = fresh_turn_cancel();
    after_mouse_outcome(
        outcome,
        cmd_tx,
        &mut cancel,
        &mut turn_gen,
        None,
        &mut running,
        chat,
        &mut follow,
        child_runtime,
        &turn_cancel,
        &mut mode_flash,
        7,
        body_pending,
    )
    .await;
    assert!(running, "a mouse click alone never flips `running` off");
    mode_flash
}

/// Arm `call_id` in `chat` as the first click would have.
fn armed(chat: &mut ChatView, call_id: &str) {
    chat.cancel_arm = Some(CancelArm {
        call_id: call_id.into(),
        armed_at: Instant::now(),
    });
}

/// `(done, cancelled, summary)` of the subagent block `id`, or `None` when
/// the view holds no such block.
fn subagent_state(chat: &ChatView, id: &str) -> Option<(bool, bool, String)> {
    chat.blocks.iter().rev().find_map(|b| match b {
        ChatBlock::Subagent {
            id: bid,
            done,
            cancelled,
            summary,
            ..
        } if bid == id => Some((*done, *cancelled, summary.clone())),
        _ => None,
    })
}

/// The first click only flashes the prompt on the current anim tick: no
/// token fires, the arm stays in place for the second click, nothing is
/// marked, and the running count is untouched.
#[tokio::test]
async fn armed_outcome_only_flashes_the_prompt_and_keeps_the_arm() {
    let (child_runtime, tokens) = runtime_with_children(&["call-1"]);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(4);
    let mut chat = ChatView::default();
    chat.apply(&SessionEvent::SubagentStart {
        id: "call-1".into(),
        kind: "explore".into(),
        prompt: "dig".into(),
        child_session_id: "c1".into(),
    });
    armed(&mut chat, "call-1");
    let flash = dispatch(
        MouseOutcome::CancelSubagentArmed,
        &cmd_tx,
        &mut chat,
        &child_runtime,
        &mut false,
    )
    .await;
    assert_eq!(
        flash,
        Some((
            "click \u{2715} again to cancel this subagent".to_string(),
            7
        ))
    );
    assert!(!tokens[0].is_cancelled(), "the first click cancels nothing");
    assert_eq!(
        chat.cancel_arm.as_ref().map(|a| a.call_id.as_str()),
        Some("call-1"),
        "the arm survives for the second click"
    );
    assert_eq!(
        subagent_state(&chat, "call-1"),
        Some((false, false, String::new()))
    );
    assert_eq!(chat.subagents_running, 1);
    assert!(cmd_rx.try_recv().is_err(), "no worker command is needed");
}

/// The first click flips the row's button label (` \u{2715} cancel ` to
/// ` \u{2715} again? `), and the event loop paints that label from its CACHED
/// display copy, which re-caches only on the 333 ms body ticker. The armed
/// outcome therefore marks the body dirty on the click itself: the next loop
/// turn re-caches, so the label (and the hit strip's `armed` flag) flips
/// with the very next frame instead of up to one body tick later - no body
/// tick needs to advance in between.
#[tokio::test]
async fn armed_outcome_marks_the_body_dirty_so_the_next_frame_flips_the_label() {
    let (child_runtime, _tokens) = runtime_with_children(&["call-1"]);
    let (cmd_tx, _cmd_rx) = mpsc::channel::<UiCmd>(4);
    let mut chat = ChatView::default();
    chat.apply(&SessionEvent::SubagentStart {
        id: "call-1".into(),
        kind: "explore".into(),
        prompt: "dig".into(),
        child_session_id: "c1".into(),
    });
    // The copy the previous frame was painted from: a running row, button
    // unarmed (the recorder reads `armed_for`, exactly like `render_hits`).
    let painted_before = chat.clone();
    assert!(
        !crate::subagent_cancel::armed_for(&painted_before, "call-1"),
        "the pre-click copy paints the plain label"
    );
    armed(&mut chat, "call-1"); // what `handle_mouse` did on the click
    assert!(
        crate::subagent_cancel::armed_for(&chat, "call-1"),
        "the live view holds the arm"
    );

    // No body tick is pending when the click's outcome is dispatched.
    let mut body_pending = false;
    let flash = dispatch(
        MouseOutcome::CancelSubagentArmed,
        &cmd_tx,
        &mut chat,
        &child_runtime,
        &mut body_pending,
    )
    .await;
    assert!(flash.is_some(), "the prompt flash is still raised");
    assert!(
        body_pending,
        "the armed click must re-cache the display copy on its own loop turn"
    );

    // The loop's cache gate (`app.rs`): with the flag set the display copy
    // is taken from the live view on this very turn; without it the stale
    // copy would keep painting ` \u{2715} cancel ` until the body ticker.
    let mut painted_next = painted_before.clone();
    if body_pending {
        painted_next = chat.clone();
    }
    assert!(
        crate::subagent_cancel::armed_for(&painted_next, "call-1"),
        "the next frame paints the armed label without a body tick"
    );

    // The second click repaints too (the button vanishes with the row's
    // running state): it must mark the body dirty the same way.
    let mut body_pending = false;
    dispatch(
        MouseOutcome::CancelSubagent {
            call_id: "call-1".into(),
        },
        &cmd_tx,
        &mut chat,
        &child_runtime,
        &mut body_pending,
    )
    .await;
    assert!(
        body_pending,
        "the firing click must re-cache so the spent button drops at once"
    );
}

/// The second click: the clicked child's token fires, its sibling's does not,
/// the arm is spent, and the flash reports the cancel on the current anim
/// tick. The row flips to done / cancelled right away - the real
/// `SubagentEnd{cancelled}` frame only refreshes it and must NOT count the
/// child against `subagents_running` a second time.
#[tokio::test]
async fn cancel_subagent_outcome_fires_only_the_clicked_child_and_marks_it_done_once() {
    let (child_runtime, tokens) = runtime_with_children(&["call-1", "call-2"]);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(4);
    let mut chat = ChatView::default();
    for (id, child) in [("call-1", "c1"), ("call-2", "c2")] {
        chat.apply(&SessionEvent::SubagentStart {
            id: id.into(),
            kind: "explore".into(),
            prompt: "dig".into(),
            child_session_id: child.into(),
        });
    }
    assert_eq!(chat.subagents_running, 2);
    armed(&mut chat, "call-1");
    let flash = dispatch(
        MouseOutcome::CancelSubagent {
            call_id: "call-1".into(),
        },
        &cmd_tx,
        &mut chat,
        &child_runtime,
        &mut false,
    )
    .await;
    assert!(tokens[0].is_cancelled(), "the clicked child is cancelled");
    assert!(!tokens[1].is_cancelled(), "the sibling keeps running");
    assert_eq!(flash, Some(("\u{2715} subagent cancelled".to_string(), 7)));
    assert!(cmd_rx.try_recv().is_err(), "no worker command is needed");
    assert_eq!(
        chat.cancel_arm, None,
        "the arm is spent by the firing click"
    );
    assert_eq!(
        subagent_state(&chat, "call-1"),
        Some((true, true, "cancelled".to_string())),
        "the row is optimistically done / cancelled"
    );
    assert_eq!(
        subagent_state(&chat, "call-2"),
        Some((false, false, String::new())),
        "the sibling's row keeps running"
    );
    assert_eq!(chat.subagents_running, 1, "counted once, right away");

    // The real terminal frame for the cancelled child: fields refreshed, no
    // second decrement.
    chat.apply(&SessionEvent::SubagentEnd {
        id: "call-1".into(),
        ok: false,
        cancelled: true,
        summary: "cancelled".into(),
    });
    assert_eq!(
        subagent_state(&chat, "call-1"),
        Some((true, true, "cancelled".to_string()))
    );
    assert_eq!(chat.subagents_running, 1, "not counted twice");
    // The sibling's own end frame still counts normally.
    chat.apply(&SessionEvent::SubagentEnd {
        id: "call-2".into(),
        ok: true,
        cancelled: false,
        summary: "(2 tool calls) done".into(),
    });
    assert_eq!(chat.subagents_running, 0);
    assert_eq!(
        subagent_state(&chat, "call-2"),
        Some((true, false, "(2 tool calls) done".into()))
    );
}

/// The firing outcome spends a stale arm too (it never survives the second
/// click), whatever child it named.
#[tokio::test]
async fn cancel_outcome_clears_a_stale_arm_of_another_child() {
    let (child_runtime, tokens) = runtime_with_children(&["call-1"]);
    let (cmd_tx, _cmd_rx) = mpsc::channel::<UiCmd>(4);
    let mut chat = ChatView::default();
    armed(&mut chat, "someone-else");
    dispatch(
        MouseOutcome::CancelSubagent {
            call_id: "call-1".into(),
        },
        &cmd_tx,
        &mut chat,
        &child_runtime,
        &mut false,
    )
    .await;
    assert!(tokens[0].is_cancelled());
    assert_eq!(chat.cancel_arm, None);
    assert!(
        matches!(chat.blocks.last(), Some(ChatBlock::Marker(_))),
        "a view without the child's block keeps the defensive end marker"
    );
}

/// A finished child has no registered token: nothing fires (no panic), no
/// block is touched, the arm is still spent, and the flash says so instead
/// of claiming a cancel.
#[tokio::test]
async fn cancel_subagent_outcome_for_an_unknown_child_only_flashes() {
    let (child_runtime, tokens) = runtime_with_children(&["call-1"]);
    let (cmd_tx, _cmd_rx) = mpsc::channel::<UiCmd>(4);
    let mut chat = ChatView::default();
    chat.apply(&SessionEvent::SubagentStart {
        id: "gone".into(),
        kind: "explore".into(),
        prompt: "dig".into(),
        child_session_id: "c-gone".into(),
    });
    let blocks_before = chat.blocks.len();
    armed(&mut chat, "gone");
    let flash = dispatch(
        MouseOutcome::CancelSubagent {
            call_id: "gone".into(),
        },
        &cmd_tx,
        &mut chat,
        &child_runtime,
        &mut false,
    )
    .await;
    assert!(
        !tokens[0].is_cancelled(),
        "an unrelated child is never touched"
    );
    assert_eq!(flash, Some(("subagent already finished".to_string(), 7)));
    assert_eq!(chat.cancel_arm, None, "the arm is spent either way");
    assert_eq!(chat.blocks.len(), blocks_before, "no fallback marker");
    assert_eq!(
        subagent_state(&chat, "gone"),
        Some((false, false, String::new()))
    );
    assert_eq!(chat.subagents_running, 1, "nothing counted");
}

/// Guard for the arm-window constant: it must equal the status-flash lifetime
/// (`MODE_FLASH_TICKS` x `ANIM_TICK_MS`) so prompt and arm lapse together.
#[test]
fn arm_window_equals_the_flash_lifetime() {
    assert_eq!(
        SUBAGENT_CANCEL_ARM_MS,
        u64::from(crate::frame::MODE_FLASH_TICKS) * ANIM_TICK_MS
    );
}

/// `None` (ordinary clicks) changes nothing: no token, no flash, no command.
#[tokio::test]
async fn none_outcome_is_a_no_op() {
    let (child_runtime, tokens) = runtime_with_children(&["call-1"]);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(4);
    let mut chat = ChatView::default();
    let mut body_pending = false;
    let flash = dispatch(
        MouseOutcome::None,
        &cmd_tx,
        &mut chat,
        &child_runtime,
        &mut body_pending,
    )
    .await;
    assert_eq!(flash, None);
    assert!(!tokens[0].is_cancelled());
    assert!(cmd_rx.try_recv().is_err());
    // Nothing was repainted: an ordinary click must not force a display
    // re-cache either (that is the cancel confirm's rule, not every click's).
    assert!(!body_pending, "a no-op outcome leaves the body flag alone");
}

/// The steer branch is unchanged by the dispatch: a remote running parent's
/// `>` click still reaches the worker as an `Interrupt`, with no flash.
#[tokio::test]
async fn steer_submit_outcome_still_runs_the_steer_flow() {
    let (child_runtime, _tokens) = runtime_with_children(&["call-1"]);
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(4);
    let mut chat = ChatView {
        remote: true,
        steer_items: vec![(1, "stop now".to_string())],
        ..ChatView::default()
    };
    let flash = dispatch(
        MouseOutcome::SteerSubmit,
        &cmd_tx,
        &mut chat,
        &child_runtime,
        &mut false,
    )
    .await;
    assert_eq!(flash, None, "the steer path has no flash of its own");
    assert!(
        matches!(cmd_rx.try_recv(), Ok(UiCmd::Interrupt)),
        "remote > click must still forward an interrupt to the worker"
    );
    assert!(cmd_rx.try_recv().is_err(), "nothing else on the channel");
}

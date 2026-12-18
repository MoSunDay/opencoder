//! Busy-gate tests for the agent-switch slash dispatch (`/act`, `/plan`).
//! Idle starts the control-command turn now; while a turn is in flight
//! (`running`) OR any subagent of the session is still live
//! (`subagents_running > 0`) the switch is REFUSED with the shared busy
//! flash: a mode switch never applies mid-flight and is never queued, and
//! the fully idle parent (no turn, no live children) is exactly when
//! switching is safe. Ctrl+T and Shift+Tab (act→plan) feed this same
//! dispatch after key handling; slash commands and the shortcuts therefore
//! share persistence, gating, and status updates.
//!
//! The Run arm registers a `sys_tokens_bg` request in a process-wide shared
//! slot, and the waiters below collect it from there. Every test that drives
//! the dispatch (or waits on the slot) holds `test_slot_guard()`, so parallel
//! slot-touching tests (`sys_tokens_bg_tests` slot-shape asserts, `skill_apply`
//! mirror tests) cannot replace our same-name pending entry or `poll()`-clear
//! the slot mid-wait — either would starve the waiter into a false failure.

use super::*;

use super::super::app_loop_actions::{dispatch_mode_switch, ModeSwitch};

#[test]
fn mode_switch_target_maps_primary_agent_names() {
    assert_eq!(ModeSwitch::for_agent("act"), ModeSwitch::Act);
    assert_eq!(ModeSwitch::for_agent("plan"), ModeSwitch::Plan);
}

/// Shared harness driving `dispatch_mode_switch` directly. Returns the
/// flash so the running-path tests can assert the busy refusal contract.
#[allow(clippy::type_complexity)]
async fn drive_mode_switch(
    mode: ModeSwitch,
    running: bool,
    subagents_running: u32,
) -> (
    ChatView,
    bool,
    u64,
    Option<(String, u32)>,
    mpsc::Receiver<UiCmd>,
) {
    let mut chat = ChatView {
        subagents_running,
        ..Default::default()
    };
    let mut running = running;
    let mut follow = false;
    let mut sys_tokens = 42u64; // sentinel — Run path must overwrite it
    let mut mode_flash: Option<(String, u32)> = None;
    let (cmd_tx, cmd_rx) = mpsc::channel::<UiCmd>(64);
    let mut cancel = CancellationToken::new();
    let mut turn_gen = 0u64;
    let workdir = Path::new(".");

    let flow = dispatch_mode_switch(
        mode,
        &cmd_tx,
        &mut cancel,
        &mut turn_gen,
        &mut running,
        &mut follow,
        &mut chat,
        &mut sys_tokens,
        &mut mode_flash,
        0,
        workdir,
    )
    .await;
    assert!(matches!(flow, LoopFlow::Proceed));
    (chat, running, sys_tokens, mode_flash, cmd_rx)
}

/// A turn in flight refuses the switch outright: no `UiCmd` is sent,
/// `running`/`sys_tokens` stay untouched, nothing is queued, and the shared
/// busy flash ("任务运行中不可切换状态") names the refusal. (ClearContext is
/// not here — it is gated by `clear_confirm::gate` (plan mode while idle)
/// and refuses with the same shared busy flash while running, see
/// `app_loop_dispatch_cmd_tests/act_clear.rs`.)
#[tokio::test]
async fn mode_switch_while_running_refuses_with_busy_flash() {
    // Serializes against other slot-touching tests (see the module docs).
    let _slot = crate::sys_tokens_bg::test_slot_guard().lock().await;
    for (mode, prompt) in [(ModeSwitch::Act, "/act"), (ModeSwitch::Plan, "/plan")] {
        let (chat, running, sys_tokens, mode_flash, mut cmd_rx) =
            drive_mode_switch(mode, true, 0).await;
        assert!(running, "running must stay true (turn still active)");
        assert_eq!(sys_tokens, 42, "sys_tokens untouched: switch not applied");
        let flash = mode_flash.expect("the busy refusal flash must be set");
        assert!(
            flash.0.contains("任务运行中不可切换状态"),
            "flash must name the refusal for {prompt}; got {:?}",
            flash.0
        );
        assert!(
            cmd_rx.try_recv().is_err(),
            "no command should be sent while running"
        );
        assert!(
            chat.blocks.is_empty(),
            "the refusal is a status flash, not a transcript marker, for {mode:?}"
        );
    }
}

/// While a subagent is live the switch is REFUSED even though the parent
/// session itself is idle (`running == false`): the child injects its result
/// into the parent transcript, so a switch now would re-aim the session
/// underneath that pending drain, so it can never do so. The refusal is the
/// shared busy flash only: no `UiCmd` is sent, no optimistic chip flip
/// happens (`agent` keeps the fixture's starting value, never the target),
/// `sys_tokens` stays untouched, and nothing lands in the transcript; the
/// user retries once the parent is fully idle. (This inverts the earlier
/// pin that ran the switch at the parent's idle boundary regardless of
/// live children.)
#[tokio::test]
async fn mode_switch_with_live_subagent_is_refused() {
    // Serializes against other slot-touching tests (see the module docs).
    let _slot = crate::sys_tokens_bg::test_slot_guard().lock().await;
    // The fixture starts from `ChatView::default()` with only
    // `subagents_running` overridden: this is the pre-call `agent`.
    let agent_before = ChatView::default().agent;
    for (mode, prompt) in [(ModeSwitch::Act, "/act"), (ModeSwitch::Plan, "/plan")] {
        let target = prompt.trim_start_matches('/');
        let (chat, running, sys_tokens, mode_flash, mut cmd_rx) =
            drive_mode_switch(mode, false, 1).await;
        assert!(
            !running,
            "no switch turn may start while a subagent is live"
        );
        assert_eq!(sys_tokens, 42, "sys_tokens untouched: switch not applied");
        let flash = mode_flash.expect("the busy refusal flash must be set");
        assert!(
            flash.0.contains("任务运行中不可切换状态"),
            "flash must name the shared busy refusal for {prompt}; got {:?}",
            flash.0
        );
        assert!(
            cmd_rx.try_recv().is_err(),
            "no command should be sent while a subagent is live"
        );
        assert_eq!(
            chat.agent, agent_before,
            "no optimistic chip flip while a subagent is live"
        );
        assert_ne!(
            chat.agent, target,
            "the chip must not read {target} after a refusal"
        );
        assert!(
            chat.blocks.is_empty(),
            "the refusal is a status flash, not a transcript marker, for {mode:?}"
        );
    }
}

/// Wait (bounded) for the deferred sys-token estimate requested by the Run
/// arm and assert it equals the synchronous estimator. Named delivery: a
/// concurrent request for another agent must not mask (or replace) this
/// value. The estimate is plain FS IO on the blocking pool — the chip value
/// is the same number, only its landing frame moves (see
/// `crate::sys_tokens_bg`).
async fn wait_estimate(target: &str, mut sys_tokens: u64) -> u64 {
    let want = crate::app_helpers::sys_tokens_for(target, Path::new("."), None);
    for _ in 0..500 {
        if let Some(v) = crate::sys_tokens_bg::poll_named(target) {
            sys_tokens = v;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        sys_tokens, want,
        "the deferred estimate must backfill the same value the sync path produced"
    );
    sys_tokens
}

/// From idle, each switch command flips the agent chip OPTIMISTICALLY (the
/// worker round-trip — persist + harness prep — is pure latency for a
/// brand-new session), submits its control-command prompt after the
/// ResetCancel preamble, requests the sys-token estimate off-thread and sets
/// the mode flash, then flips the local running/follow state.
#[tokio::test]
async fn mode_switch_from_idle_submits_control_prompt() {
    let _slot = crate::sys_tokens_bg::test_slot_guard().lock().await;
    for (mode, prompt) in [(ModeSwitch::Act, "/act"), (ModeSwitch::Plan, "/plan")] {
        let target = prompt.trim_start_matches('/');
        let (chat, running, sys_tokens, mode_flash, mut cmd_rx) =
            drive_mode_switch(mode, false, 0).await;
        assert!(running, "the switch turn starts immediately");
        assert_eq!(
            chat.agent, target,
            "chip must flip with the keypress, not with the worker round-trip"
        );
        let flash = mode_flash.expect("mode flash shows the switch");
        assert!(
            flash.0.contains(target),
            "flash should name the target mode; got {:?}",
            flash.0
        );
        let first = cmd_rx.try_recv().unwrap();
        assert!(matches!(first, UiCmd::ResetCancel(_, _)));
        match cmd_rx.try_recv().unwrap() {
            UiCmd::Prompt(text, _) => assert_eq!(text, prompt),
            other => panic!("expected Prompt({prompt}), got {other:?}"),
        }
        assert!(chat.blocks.is_empty(), "no refusal marker on the Run path");
        wait_estimate(target, sys_tokens).await;
    }
}

/// The Run arm also requests the sys-token estimate off the UI thread: the
/// dispatch itself must not block on the FS walk (the landing value is
/// asserted by `mode_switch_from_idle_submits_control_prompt`; here we pin
/// that a request exists and lands into the shared slot).
#[tokio::test]
async fn mode_switch_request_defers_the_token_estimate() {
    let _slot = crate::sys_tokens_bg::test_slot_guard().lock().await;
    let (_, _, _, _, mut cmd_rx) = drive_mode_switch(ModeSwitch::Plan, false, 0).await;
    match cmd_rx.try_recv().unwrap() {
        UiCmd::ResetCancel(_, _) => {}
        other => panic!("expected ResetCancel preamble, got {other:?}"),
    }
    let want = crate::app_helpers::sys_tokens_for("plan", Path::new("."), None);
    let mut landed = None;
    for _ in 0..500 {
        if let Some(v) = crate::sys_tokens_bg::poll_named("plan") {
            landed = Some(v);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        landed,
        Some(want),
        "the switch must have requested the estimate (slot delivers it)"
    );
}


#[tokio::test]
async fn mode_switch_refused_while_bg_shells_running() {
    for mode in [ModeSwitch::Plan, ModeSwitch::Act] {
        let mut chat = ChatView {
            bg_shells_running: 1,
            ..Default::default()
        };
        let mut running = false;
        let mut follow = false;
        let mut sys_tokens = 42u64;
        let mut mode_flash: Option<(String, u32)> = None;
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(64);
        let mut cancel = CancellationToken::new();
        let mut turn_gen = 0u64;
        let flow = dispatch_mode_switch(
            mode,
            &cmd_tx,
            &mut cancel,
            &mut turn_gen,
            &mut running,
            &mut follow,
            &mut chat,
            &mut sys_tokens,
            &mut mode_flash,
            0,
            Path::new("."),
        )
        .await;
        assert!(flow == LoopFlow::Proceed);
        assert!(
            cmd_rx.try_recv().is_err(),
            "mode switch {mode:?} must be refused while bg_shells_running > 0"
        );
        assert!(
            mode_flash.is_some(),
            "refusal must surface a busy flash for {mode:?}"
        );
        assert!(!running);
    }
}

#[test]
fn compact_gate_refused_while_bg_shells_running() {
    let mut chat = ChatView {
        bg_shells_running: 2,
        ..Default::default()
    };
    assert_eq!(
        crate::worker::gate_compact(chat.has_live_background()),
        crate::worker::CompactGate::SkipRunning
    );
    chat.bg_shells_running = 0;
    assert_eq!(
        crate::worker::gate_compact(chat.has_live_background()),
        crate::worker::CompactGate::Run
    );
}

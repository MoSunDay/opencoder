//! Armed clear-context guard (`/act_clear_context` after Shift+Tab), split
//! out of `app_loop_actions.rs` to keep that file under the 800-line cap:
//! the unattended fire (`fire_clear_confirm`, re-checking the admission gate
//! first), the manual fire (`fire_clear_confirm_now`, which interrupts a live
//! subagent drain through `app_loop_actions::cancel_running_turn`), the
//! armed-guard key handling and the anim-tick countdown / auto-fire. The
//! `pub(crate)` items are re-exported from `app_loop.rs`, so the call sites
//! in the event loop keep their `app_loop::…` paths.

use crossterm::event::KeyEvent;
use std::path::Path;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::app_loop_actions::cancel_running_turn;
use super::LoopFlow;
use crate::app_helpers::{start_turn, worker_dead};
use crate::chat::ChatView;
use crate::clear_confirm::refuse_fire;
use crate::worker::UiCmd;

/// Fire an armed clear-context confirm at its (unattended) expiry or from
/// idle. The admission gate (`clear_confirm::gate`: plan mode, no parent
/// turn in flight) is re-checked first: a guard armed while idle can meet a
/// later idle-rekick turn or a mode change, and is then refused with a flash
/// (no queue arm — running never arms, see [`crate::clear_confirm::arm_or_refuse`]).
/// Admitted: the control-command turn starts now, mirroring the
/// `dispatch_mode_switch` Run arm (queue params stay in the signature for
/// the callers' single state set). Manual confirmation routes through
/// [`fire_clear_confirm_now`] instead.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fire_clear_confirm(
    cc: crate::clear_confirm::ClearConfirm,
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    turn_gen: &mut u64,
    running: &mut bool,
    follow: &mut bool,
    chat: &mut ChatView,
    sys_tokens: &mut u64,
    mode_flash: &mut Option<(String, u32)>,
    anim_tick: u32,
    workdir: &Path,
    _admit_tx: &mpsc::Sender<crate::queue_admitter::AdmitReq>,
    _admit_st: &mut crate::queue_admitter::AdmitUiState,
    _queue_items: &mut Vec<(i64, String)>,
    _pending_images: &mut Vec<(String, String)>,
    _session_id: &str,
    history: &mut Vec<String>,
    hist_idx: &mut Option<usize>,
    body_refresh_pending: &mut bool,
) -> LoopFlow {
    if let Some(flash) = refuse_fire(&cc, *running, chat, history, hist_idx, anim_tick) {
        *mode_flash = Some(flash);
        return LoopFlow::Proceed;
    }
    let text = crate::clear_confirm::command_text(&cc);
    // Echo discipline for the fired command lives in
    // `echo_clear_context_fire`: the compound tail echoes and is remembered;
    // a BARE command drops any echo residue from the interrupted turn.
    crate::app_helpers::echo_clear_context_fire(chat, &text);
    // ↑ recalls the fired command, same as the mode-switch dispatch.
    crate::app_helpers::push_history(history, hist_idx, &text);
    // Same defer-and-backfill contract as `dispatch_mode_switch`
    // (`sys_tokens_bg`): the estimate is plain FS IO and must not gate the
    // fire frame; the ticker lands it within one anim tick.
    //
    // Requested under the MODE the fire enters (act), like the mode-switch
    // dispatch — never under the command name: `act_clear_context` is no
    // agent, so its estimate is 0; the ticker serves the newest entry and
    // clears the rest, so that zero would land in `sys_tokens` and evict the
    // real in-flight estimate queued behind it.
    let mode = crate::clear_confirm::CLEAR_CONTEXT_MODE;
    let estimate = crate::sys_tokens_bg::request(mode, workdir, None);
    if let Some(value) = crate::sys_tokens_bg::peek(&estimate) {
        *sys_tokens = value;
    }
    *mode_flash = Some((format!("\u{2192} {mode} mode"), anim_tick));
    if !start_turn(cmd_tx, cancel, turn_gen, UiCmd::Prompt(text, Vec::new())).await {
        worker_dead(chat);
        return LoopFlow::Quit;
    }
    *running = true;
    *follow = true;
    chat.begin_turn();
    // The echo + fresh turn changed the body: refresh the display cache on
    // this loop turn so the first frame after firing is never the stale one.
    *body_refresh_pending = true;
    LoopFlow::Proceed
}

/// Manual confirmation (a second Shift+Tab or Enter on the armed guard)
/// fires NOW: a human explicitly asked for the fold. The admission gate is
/// re-checked first — a parent turn in flight is refused (never interrupted
/// into a fold), exactly like the unattended expiry. Only the subagent drain
/// (parent idle, `subagents_running > 0`) is still interrupted — cancel
/// token + child cancels + interrupted marker, the same `cancel_running_turn`
/// semantics as the double-Esc hard-abort — so the clear turn starts
/// immediately instead of waiting behind the draining turn.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fire_clear_confirm_now(
    cc: crate::clear_confirm::ClearConfirm,
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    turn_gen: &mut u64,
    running: &mut bool,
    follow: &mut bool,
    chat: &mut ChatView,
    sys_tokens: &mut u64,
    mode_flash: &mut Option<(String, u32)>,
    anim_tick: u32,
    workdir: &Path,
    admit_tx: &mpsc::Sender<crate::queue_admitter::AdmitReq>,
    admit_st: &mut crate::queue_admitter::AdmitUiState,
    queue_items: &mut Vec<(i64, String)>,
    pending_images: &mut Vec<(String, String)>,
    session_id: &str,
    history: &mut Vec<String>,
    hist_idx: &mut Option<usize>,
    child_runtime: &mut crate::worker::ChildRuntimeHandles,
    cancelled: &mut bool,
    body_refresh_pending: &mut bool,
) -> LoopFlow {
    if let Some(flash) = refuse_fire(&cc, *running, chat, history, hist_idx, anim_tick) {
        *mode_flash = Some(flash);
        return LoopFlow::Proceed;
    }
    // Only the subagent drain is interrupted (a running parent was refused
    // above): during the drain window the parent already reports idle while
    // the worker is still inside its (continuing) turn — without this the
    // manual confirm would wait behind that turn instead of executing act
    // immediately.
    if chat.subagents_running > 0 {
        cancel_running_turn(
            chat,
            cancel,
            turn_gen,
            child_runtime,
            running,
            cancelled,
            follow,
        )
        .await;
    }
    fire_clear_confirm(
        cc,
        cmd_tx,
        cancel,
        turn_gen,
        running,
        follow,
        chat,
        sys_tokens,
        mode_flash,
        anim_tick,
        workdir,
        admit_tx,
        admit_st,
        queue_items,
        pending_images,
        session_id,
        history,
        hist_idx,
        body_refresh_pending,
    )
    .await
}

/// Armed-guard key handling with all side effects: fire early on Enter or a
/// second Shift+Tab (`fire_clear_confirm_now` — a manual confirm starts the
/// clear turn immediately, interrupting a live subagent drain; a running
/// parent turn is refused by the gate) — the composer
/// text typed during the live window merges into the compound rest first, so
/// a submission executes right away with what was typed — cancel on Esc (回撤
/// marker + draft restore), let plain editing keys through. Returns true when
/// the worker died firing (caller quits).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_confirm_key(
    clear_confirm: &mut Option<crate::clear_confirm::ClearConfirm>,
    k: KeyEvent,
    input: &mut String,
    cursor_idx: &mut usize,
    undo_state: &mut crate::undo::UndoState,
    chat: &mut ChatView,
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    turn_gen: &mut u64,
    running: &mut bool,
    follow: &mut bool,
    sys_tokens: &mut u64,
    mode_flash: &mut Option<(String, u32)>,
    anim_tick: u32,
    workdir: &Path,
    admit_tx: &mpsc::Sender<crate::queue_admitter::AdmitReq>,
    admit_st: &mut crate::queue_admitter::AdmitUiState,
    queue_items: &mut Vec<(i64, String)>,
    pending_images: &mut Vec<(String, String)>,
    session_id: &str,
    history: &mut Vec<String>,
    hist_idx: &mut Option<usize>,
    child_runtime: &mut crate::worker::ChildRuntimeHandles,
    cancelled: &mut bool,
    body_refresh_pending: &mut bool,
) -> bool {
    match crate::clear_confirm::intercept(clear_confirm, input, cursor_idx, undo_state, k) {
        Some(crate::clear_confirm::ConfirmFlow::Fire) => {
            if let Some(mut cc) = clear_confirm.take() {
                // The submission confirms the countdown: fold the text typed
                // during the window into the compound rest and fire now
                // instead of waiting out the window.
                crate::clear_confirm::merge_typed(&mut cc, input);
                input.clear();
                *cursor_idx = 0;
                crate::undo::reset(undo_state, input, 0);
                return matches!(
                    fire_clear_confirm_now(
                        cc,
                        cmd_tx,
                        cancel,
                        turn_gen,
                        running,
                        follow,
                        chat,
                        sys_tokens,
                        mode_flash,
                        anim_tick,
                        workdir,
                        admit_tx,
                        admit_st,
                        queue_items,
                        pending_images,
                        session_id,
                        history,
                        hist_idx,
                        child_runtime,
                        cancelled,
                        body_refresh_pending,
                    )
                    .await,
                    LoopFlow::Quit
                );
            }
            false
        }
        Some(crate::clear_confirm::ConfirmFlow::Cancel) => {
            crate::clear_confirm::push_cancel_marker(chat);
            // Idle freezes anim_tick once the guard is gone, so a leftover
            // flash would stay pinned on screen forever — drop the chip.
            *mode_flash = None;
            // The cancel marker changed the body: re-cache now, not behind
            // the 333ms body ticker (first frame must drop the chip).
            *body_refresh_pending = true;
            false
        }
        None => false,
    }
}

/// Anim-tick side of the armed guard: refresh the countdown chip and
/// auto-fire when the window elapsed. Returns true when the worker died
/// firing (caller quits).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn confirm_tick(
    clear_confirm: &mut Option<crate::clear_confirm::ClearConfirm>,
    mode_flash: &mut Option<(String, u32)>,
    anim_tick: u32,
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    running: &mut bool,
    follow: &mut bool,
    chat: &mut ChatView,
    sys_tokens: &mut u64,
    workdir: &Path,
    admit_tx: &mpsc::Sender<crate::queue_admitter::AdmitReq>,
    admit_st: &mut crate::queue_admitter::AdmitUiState,
    queue_items: &mut Vec<(i64, String)>,
    pending_images: &mut Vec<(String, String)>,
    session_id: &str,
    history: &mut Vec<String>,
    hist_idx: &mut Option<usize>,
    turn_gen: &mut u64,
    body_refresh_pending: &mut bool,
) -> bool {
    if let Some(cc) = crate::clear_confirm::tick(clear_confirm, mode_flash, anim_tick) {
        return matches!(
            fire_clear_confirm(
                cc,
                cmd_tx,
                cancel,
                turn_gen,
                running,
                follow,
                chat,
                sys_tokens,
                mode_flash,
                anim_tick,
                workdir,
                admit_tx,
                admit_st,
                queue_items,
                pending_images,
                session_id,
                history,
                hist_idx,
                body_refresh_pending,
            )
            .await,
            LoopFlow::Quit
        );
    }
    false
}

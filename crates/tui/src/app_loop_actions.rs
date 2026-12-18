//! Agent-switch slash-command dispatch (`/act`, `/plan`,
//! `/act_clear_context`) extracted from `app_loop.rs` to keep that file under
//! the 800-line cap. The two mode switches share one gate-and-start flow: a
//! running busy gate, then submission of the control-command text as a pure
//! prompt; the clear-context fold goes through the gated `clear_confirm`
//! countdown guard (arm -> fire). The `pub(crate)` items are re-exported
//! from `app_loop.rs`, so the call sites in `dispatch_command` stay thin.
//! The armed-guard fire / key / tick handlers live in `app_loop_confirm.rs`.

use std::path::Path;

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::LoopFlow;
use crate::app_helpers::{
    collapse_view, outcome_repaints_body, start_turn, worker_dead, MouseOutcome,
};
use crate::chat::ChatView;
use crate::theme;
use std::sync::Arc;

use opencoder_core::Config;
use opencoder_store::Store;

use crate::cache_salt_menu::CacheSaltMenu;
use crate::command::SlashAction;
use crate::local_cmd;
use crate::model_menu::ModelMenu;
use crate::worker::{
    gate_compact, gate_config_menu, gate_switch, CompactGate, ConfigMenuGate, SwitchGate, UiCmd,
};

/// Which agent-switch command triggered the dispatch. Parameterizes the
/// control-command prompt text submitted to the runner. The clear-context
/// fold is NOT here: it is destructive, so it goes through the
/// `clear_confirm` countdown guard (arm -> fire/cancel) instead — and that
/// guard is itself gated (`clear_confirm::gate`: plan mode, idle).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ModeSwitch {
    Act,
    Plan,
}

impl ModeSwitch {
    pub(crate) fn for_agent(agent: &str) -> Self {
        if agent == "act" {
            Self::Act
        } else {
            Self::Plan
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            ModeSwitch::Act => "/act",
            ModeSwitch::Plan => "/plan",
        }
    }
}

/// Dispatch an act/plan switch command through the worker.
/// `run_with_registry` short-circuits them (no LLM call) and emits
/// `AgentSwitch` / `TranscriptReset` + `Done`. No user echo — the popup path
/// never calls `push_user`.
///
/// BUSY = REFUSED (never queued): idle starts the control-command turn now;
/// while a turn is in flight (`running`) the switch is refused with the
/// shared busy flash (`mode_switch_busy_flash`) — a mid-turn switch would
/// re-aim the session the worker is streaming into, so it is neither applied
/// nor deferred to a boundary; the user retries when idle. A live subagent
/// counts as busy too (`chat.subagents_running > 0`): its result drains
/// into the parent transcript, so the switch is refused while it runs and
/// the user retries once the parent is fully idle. A refusal never flips
/// the chip optimistically; the flash is its only visible effect.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn dispatch_mode_switch(
    mode: ModeSwitch,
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
) -> LoopFlow {
    if chat.remote {
        *mode_flash = Some((
            "Mode controls are available for /agent self tasks".into(),
            anim_tick,
        ));
        return LoopFlow::Proceed;
    }
    match gate_switch(*running, chat.active_background_count()) {
        SwitchGate::Run => {
            let name = mode.prompt().trim_start_matches('/');
            // Optimistic chip flip: the worker round-trip (persist + harness
            // prep) is pure latency before the first `[plan]` frame — on a
            // brand-new session it degenerates into a zero-row UPDATE plus
            // write-lock/fsync waits — so the chip belongs to the keypress,
            // not to the DB write. The worker stays authoritative: its
            // AgentSwitch event re-folds the same value, and the gen-guarded
            // TurnDone of a FAILED turn snaps the chip back; a stale TurnDone
            // (gen mismatch) is dropped without touching it.
            chat.fold_agent_switch(name);
            // The estimate reads instructions + skill dirs + tool schemas
            // (plain FS IO): compute it on the blocking pool and keep the
            // stale value until it lands (see `sys_tokens_bg`) — the flip
            // frame must never wait on it. A warm cache may already be done.
            let estimate = crate::sys_tokens_bg::request(name, workdir, None);
            if let Some(value) = crate::sys_tokens_bg::peek(&estimate) {
                *sys_tokens = value;
            }
            *mode_flash = Some((format!("\u{2192} {name} mode"), anim_tick));
            if !start_turn(
                cmd_tx,
                cancel,
                turn_gen,
                UiCmd::Prompt(mode.prompt().into(), Vec::new()),
            )
            .await
            {
                worker_dead(chat);
                return LoopFlow::Quit;
            }
            *running = true;
            *follow = true;
            chat.begin_turn();
        }
        SwitchGate::SkipRunning => {
            // Refuse, don't queue: the in-flight turn (or a live subagent
            // draining into the parent transcript) owns the session and a
            // mid-flight re-aim is exactly what the gate exists to prevent.
            *mode_flash = Some(crate::app_helpers::mode_switch_busy_flash(anim_tick));
        }
    }
    LoopFlow::Proceed
}

/// Shared dispatch for picker and typed slash commands. Menu/chrome commands
/// return `Proceed`; mode switches return their gate-and-start flow and are
/// refused (never queued) while a turn is running (see
/// `dispatch_mode_switch`); clear-context arms its countdown guard only in
/// plan mode while idle (`clear_confirm::arm_or_refuse`) and refuses with a
/// flash otherwise.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn dispatch_slash_action(
    action: SlashAction,
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    chat: &mut ChatView,
    sidecar_ask: &mpsc::Sender<crate::sidecar_ui::SidecarCmd>,
    running: &mut bool,
    follow: &mut bool,
    store: &Arc<dyn Store>,
    session_id: &str,
    task_picker: &mut Option<crate::task::TaskPicker>,
    model_menu: &mut Option<ModelMenu>,
    mcp_menu: &mut Option<crate::mcp_menu::McpMenu>,
    cli_menu: &mut Option<crate::cli_menu::CliMenu>,
    skill_toggle_menu: &mut Option<crate::skill_menu::SkillMenu>,
    cache_salt_menu: &mut Option<CacheSaltMenu>,
    agent_name: &str,
    config: &mut Config,
    workdir: &Path,
    mode_flash: &mut Option<(String, u32)>,
    anim_tick: u32,
    sys_tokens: &mut u64,
    plan_edit: &mut Option<crate::plan_edit::PlanEdit>,
    notepad: &mut Option<crate::notepad::NotepadView>,
    clear_confirm: &mut Option<crate::clear_confirm::ClearConfirm>,
    // `/agent` picker slot — the Agent arm fills it; every other action
    // leaves it untouched. (Trailing param so existing call sites can
    // append one argument instead of reshuffling.)
    agent_menu: &mut Option<crate::agent_menu::AgentMenu>,
    // `/subtasks` fullscreen view slot — the Subtasks arm fills it; every
    // other action leaves it untouched (trailing param, same pattern).
    subtask_view: &mut Option<crate::subtask_detail::SubtaskView>,
    // Turn generation: threaded to `start_turn` / `dispatch_mode_switch` so
    // stale completions from cancelled turns are dropped (trailing param).
    turn_gen: &mut u64,
) -> LoopFlow {
    if chat.remote
        && !matches!(
            action,
            SlashAction::Task | SlashAction::Agent | SlashAction::Notepad | SlashAction::Stop
        )
    {
        *mode_flash = Some((
            "This control is available for /agent self tasks".into(),
            anim_tick,
        ));
        return LoopFlow::Proceed;
    }
    match action {
        SlashAction::Task => {
            let sessions = store
                .list_sessions(&opencoder_store::SessionFilter::default())
                .await
                .unwrap_or_default();
            *task_picker = Some(crate::task::TaskPicker::new(
                sessions,
                session_id.to_string(),
            ));
        }
        SlashAction::Fork => {
            let sessions = store
                .list_sessions(&opencoder_store::SessionFilter::default())
                .await
                .unwrap_or_default();
            *task_picker = Some(crate::task::TaskPicker::new_fork(
                sessions,
                session_id.to_string(),
            ));
        }
        // `/model` and `/config` open mid-turn: a session-only model pick is
        // queued for the runner's next LLM boundary and a `/config` generation
        // save queues its runtime reload fire-and-forget (the worker applies it
        // at the turn boundary), so neither menu parks the UI loop on an ack.
        SlashAction::Model | SlashAction::Config => {
            super::app_loop_model::open_config_menu(
                action, model_menu, config, chat, agent_name, workdir,
            );
        }
        SlashAction::Env(_) => {
            match gate_config_menu(*running) {
                ConfigMenuGate::Run => {
                    super::app_loop_model::open_config_menu(
                        action, model_menu, config, chat, agent_name, workdir,
                    );
                }
                ConfigMenuGate::SkipRunning => {
                    // Refuse, don't park: the Env menu executes its disk
                    // mutation inside the key handler and then awaits a worker
                    // ack that only arrives between turns.
                    *mode_flash = Some(crate::app_helpers::config_menu_busy_flash(anim_tick));
                }
            }
        }
        SlashAction::Mcp => {
            *mcp_menu = Some(crate::mcp_menu::McpMenu::List(
                crate::mcp_menu::McpList::new(config),
            ));
        }
        SlashAction::Cli => {
            *cli_menu = Some(crate::cli_menu::CliMenu::List(
                crate::cli_menu::CliList::new(config),
            ));
        }
        SlashAction::Skill => {
            *skill_toggle_menu = Some(crate::skill_menu::SkillMenu::List(
                crate::skill_menu::SkillList::new(config),
            ));
        }
        SlashAction::Agent => {
            *agent_menu = Some(crate::agent_menu::AgentMenu::configured(config.clone()));
        }
        SlashAction::Compact => match gate_compact(*running || chat.has_live_background()) {
            CompactGate::Run => {
                if !start_turn(cmd_tx, cancel, turn_gen, UiCmd::Compact).await {
                    worker_dead(chat);
                    return LoopFlow::Quit;
                }
                *running = true;
                *follow = true;
                chat.begin_turn();
            }
            CompactGate::SkipRunning => {
                chat.push_marker(Line::from(Span::styled(
                    "[compact] busy \u{2014} retry when idle",
                    Style::default().fg(theme::warn_color()),
                )));
            }
        },
        SlashAction::CacheSalt => {
            let enabled = config.cache_salt == Some(true);
            *cache_salt_menu = Some(
                match CacheSaltMenu::build(store.as_ref(), session_id, agent_name, enabled).await {
                    Ok(m) => m,
                    Err(_) => CacheSaltMenu::parent_only(agent_name, session_id, enabled),
                },
            );
        }
        SlashAction::Act => {
            return dispatch_mode_switch(
                ModeSwitch::Act,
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
            )
            .await;
        }
        SlashAction::Plan => {
            return dispatch_mode_switch(
                ModeSwitch::Plan,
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
            )
            .await;
        }
        SlashAction::ClearContext => {
            // Destructive fold: gate (plan mode, idle) then arm the countdown
            // guard; a refusal raises its flash and arms nothing. Armed: the
            // chip counts down — Esc cancels, Enter / window-elapsed fires.
            crate::clear_confirm::arm_or_refuse(
                clear_confirm,
                chat,
                mode_flash,
                anim_tick,
                *running,
                crate::clear_confirm::CLEAR_CONTEXT_CMD,
                None,
            );
            return LoopFlow::Proceed;
        }
        SlashAction::Annotation => {
            crate::plan_edit::enter_annotation(
                plan_edit,
                chat.last_annotation_text().unwrap_or_default(),
            );
            *mode_flash = Some(("\u{2192} annotation".into(), anim_tick));
        }
        SlashAction::Notepad => {
            *notepad = Some(crate::notepad::NotepadView::new(workdir.to_path_buf()));
        }
        SlashAction::Bg => return LoopFlow::OpenBg,
        SlashAction::Ps => {
            local_cmd::run("/ps", chat).await;
        }
        SlashAction::Stop => {
            if chat.remote {
                cancel.cancel();
            } else {
                if *running || chat.bg_shells_running > 0 {
                    cancel.cancel();
                }
                local_cmd::run("/stop", chat).await;
            }
        }
        SlashAction::Subtasks => {
            // Fullscreen detail view over this session's subtask registry
            // (owned copy; `r`/watcher updates refresh it).
            let entries = crate::remote::subtasks::load_registry(store, session_id)
                .await
                .unwrap_or_default();
            *subtask_view = Some(crate::subtask_detail::SubtaskView::new(entries));
        }
        SlashAction::Sidecar => {
            // Bypass semantics: the panel opens even mid-turn — the sidecar
            // never touches the parent's steer/queue/prompt paths, so the
            // running gate does not apply. Entry destroys the previous
            // conversation, so the next question sees a fresh snapshot.
            crate::sidecar_ui::enter_panel(chat, sidecar_ask);
            *follow = true;
        }
    }
    LoopFlow::Proceed
}

/// Finish a queue-panel "submit now" (✎/>) mouse click: run the steer
/// decision and start a turn when it says so (extracted from `app.rs`'s
/// mouse arm to keep that file under the 800-line iteration cap).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn steer_submit_after_mouse(
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    turn_gen: &mut u64,
    subagent_focus: Option<usize>,
    running: &mut bool,
    chat: &mut crate::chat::ChatView,
    follow: &mut bool,
    child_runtime: &crate::worker::ChildRuntimeHandles,
    turn_cancel: &std::sync::Arc<std::sync::Mutex<CancellationToken>>,
) {
    let outcome = crate::app::steer_fire::handle_steer_submit(
        subagent_focus,
        *running,
        &child_runtime.cancels,
        &child_runtime.turn_cancels,
        turn_cancel,
        chat,
    );
    if outcome == crate::app::steer_fire::SteerSubmitOutcome::StartTurn {
        // A `>` click is an explicit submit-now: it lifts the hard-cancel
        // latch so the fresh turn resumes the normal drain semantics.
        chat.interrupt_latched = false;
        crate::app_helpers::start_turn(
            cmd_tx,
            cancel,
            turn_gen,
            UiCmd::Prompt(String::new(), Vec::new()),
        )
        .await;
        *running = true;
        chat.begin_turn();
    }
    // Remote sessions never observe the local turn_cancel token — the `>`
    // interrupt must travel to the server as a command so the remote runner
    // breaks at its boundary and claims the pending steer now. Non-blocking:
    // a wedged channel must not freeze the click path.
    if chat.remote
        && outcome == crate::app::steer_fire::SteerSubmitOutcome::SteerOnly
        && !crate::app::subagent_input::is_live_subagent_focus(chat, subagent_focus)
    {
        let _ = cmd_tx.try_send(UiCmd::Interrupt);
    }
    *follow = true;
}

/// Dispatch the event loop's mouse outcome (extracted from `app.rs`'s mouse
/// arm to keep that file under the 800-line cap). `SteerSubmit` runs the
/// queue-panel `>` flow (`steer_submit_after_mouse`); `CancelSubagentArmed`
/// (first click of the two-click confirm) only flashes the click-again
/// prompt; `CancelSubagent` (second click) spends the arm, fires that one
/// running child's hard-cancel token and marks its row done right away, so
/// the button vanishes with the running state instead of waiting for the
/// real `SubagentEnd{cancelled}` frame. `None` does nothing.
///
/// Both clicks of the cancel confirm repaint the row's button (armed label
/// on the first, no button on the second) and that label is painted from
/// the loop's CACHED display copy, which otherwise re-caches only on the
/// 333 ms body ticker — so each sets `body_refresh_pending` on the click
/// itself and the very next frame shows the new label (the rule lives in
/// `app_mouse::outcome_repaints_body`).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn after_mouse_outcome(
    outcome: MouseOutcome,
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    turn_gen: &mut u64,
    subagent_focus: Option<usize>,
    running: &mut bool,
    chat: &mut crate::chat::ChatView,
    follow: &mut bool,
    child_runtime: &crate::worker::ChildRuntimeHandles,
    turn_cancel: &std::sync::Arc<std::sync::Mutex<CancellationToken>>,
    mode_flash: &mut Option<(String, u32)>,
    anim_tick: u32,
    body_refresh_pending: &mut bool,
) {
    if outcome_repaints_body(&outcome) {
        *body_refresh_pending = true;
    }
    match outcome {
        MouseOutcome::None => {}
        MouseOutcome::SteerSubmit => {
            steer_submit_after_mouse(
                cmd_tx,
                cancel,
                turn_gen,
                subagent_focus,
                running,
                chat,
                follow,
                child_runtime,
                turn_cancel,
            )
            .await;
        }
        MouseOutcome::CancelSubagentArmed => {
            // Same 1.5 s lifetime as the arm window (`SUBAGENT_CANCEL_ARM_MS` =
            // MODE_FLASH_TICKS x ANIM_TICK_MS): prompt and arm lapse together.
            *mode_flash = Some((
                "click \u{2715} again to cancel this subagent".to_string(),
                anim_tick,
            ));
        }
        MouseOutcome::CancelSubagent { call_id } => {
            // The view whose body is on screen (the one that armed the
            // click and renders the row), like `handle_mouse` routes it.
            let view = match collapse_view(chat, subagent_focus) {
                Some(view) => view,
                None => chat,
            };
            // Spent either way (token fired, or the child had already
            // finished): the button must not keep its `again?` label.
            view.cancel_arm = None;
            *mode_flash = Some(subagent_cancel_flash(
                view,
                child_runtime,
                &call_id,
                anim_tick,
            ));
        }
    }
}

/// Fire one child's hard-cancel token and shape the transient status flash.
/// Token fired: the row is optimistically marked done (`cancelled`) so it
/// stops showing the button on the next frame; the real
/// `SubagentEnd{cancelled}` frame only refreshes the block's fields and
/// leaves the running count alone (already counted by the optimistic mark).
/// No token registered: the child already finished (e.g. the click landed
/// on a frame rendered just before `SubagentEnd`): nothing is marked and
/// the flash says so instead of claiming a cancel.
fn subagent_cancel_flash(
    chat: &mut ChatView,
    child_runtime: &crate::worker::ChildRuntimeHandles,
    call_id: &str,
    anim_tick: u32,
) -> (String, u32) {
    if !opencoder_session::fire_child_cancel(&child_runtime.cancels, call_id) {
        return ("subagent already finished".to_string(), anim_tick);
    }
    chat.mark_subagent_cancelled(call_id);
    ("\u{2715} subagent cancelled".to_string(), anim_tick)
}

/// Hard-cancel the running turn (double-Esc / Ctrl+C arm in `app.rs`):
/// cancel tokens and show the interrupted marker. Pending steer/queue rows
/// are deliberately KEPT — both in the
/// store and in the UI mirrors — so they are consumed FIFO on the next
/// submit's drain or a `>` panel drain. This matches the web
/// `/interrupt` semantics, where cancelling a run also preserves queued
/// input. We deliberately do NOT auto-restart the drain after cancel: the
/// user just explicitly cancelled, so silently resuming work would be
/// counterintuitive. The cancel also latches `chat.interrupt_latched`, which
/// keeps the idle Done boundary and the stranded-admit re-kick from arming
/// that auto-drain later — the rows wait for an explicit submit (Enter or a
/// `>` submit-now click) or a whole-view replacement. Extracted to keep
/// `app.rs` under the line cap.
pub(crate) async fn cancel_running_turn(
    chat: &mut crate::chat::ChatView,
    cancel: &mut CancellationToken,
    turn_gen: &mut u64,
    child_runtime: &mut crate::worker::ChildRuntimeHandles,
    running: &mut bool,
    cancelled: &mut bool,
    follow: &mut bool,
) {
    // Bump the turn generation: the cancelled turn's worker-side TurnDone
    // (and any admit completion in flight) will carry the OLD generation and
    // must be treated as stale — it must neither flip `running` off a turn
    // that already superseded it nor re-kick the drain after the interrupt.
    *turn_gen = turn_gen.wrapping_add(1);
    cancel.cancel();
    opencoder_session::fire_child_cancels(&child_runtime.cancels);
    chat.push_marker(ratatui::text::Line::from(ratatui::text::Span::styled(
        "[interrupted] stopping\u{2026}",
        ratatui::style::Style::default().fg(crate::theme::warn_color()),
    )));
    *running = false;
    *cancelled = true;
    *follow = true;
    // Latch the interrupt: until the user explicitly submits again (or the
    // view is replaced wholesale), no idle boundary may auto-commit the
    // preserved queue/steer rows.
    chat.interrupt_latched = true;
}

/// Ctrl+Enter / subtask-detail action: format the finished subtask's
/// question+result+tokens and admit it to the PARENT session through the
/// queue mechanism (parent running ⇒ queued at its idle boundary; idle ⇒
/// consumed immediately). When the parent is the live session the queue
/// panel shows the row; from a child session a scratch panel is used so the
/// child view never displays parent queue rows. Returns the parent pick when
/// the caller should switch back to it (parent not live), else `None`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn append_subtask_result(
    child_id: &str,
    store: &Arc<dyn Store>,
    session_id: &str,
    _chat: &mut ChatView,
    main_task_id: Option<&str>,
    admit_tx: &mpsc::Sender<crate::queue_admitter::AdmitReq>,
    admit_st: &mut crate::queue_admitter::AdmitUiState,
    queue_items: &mut Vec<(i64, String)>,
    pending_images: &mut Vec<(String, String)>,
    mode_flash: &mut Option<(String, u32)>,
    anim_tick: u32,
    turn: u64,
) -> Option<crate::task::TaskPick> {
    // Not descended from a parent task: nothing to append into.
    let parent = main_task_id?;
    let registry = crate::remote::subtasks::load_registry(store, parent)
        .await
        .unwrap_or_default();
    let Some(entry) = crate::subtask_registry::find(&registry, child_id) else {
        *mode_flash = Some(("subtask 未注册".into(), anim_tick));
        return None;
    };
    if !crate::subtask_registry::is_terminal(&entry.status) {
        *mode_flash = Some(("subtask 尚未完成，完成后再追加".into(), anim_tick));
        return None;
    }
    let text = crate::subtask_registry::append_text(entry);
    if parent == session_id {
        // Parent is the live session: the real queue panel carries the row.
        if !crate::queue_admitter::handle_queue(
            &text,
            admit_tx,
            admit_st,
            queue_items,
            pending_images,
            parent,
            turn,
        ) {
            *mode_flash = Some((
                crate::queue_admitter::QUEUE_SUBMIT_FAILED_FLASH.to_string(),
                anim_tick,
            ));
            return None;
        }
        *mode_flash = Some(("subtask 结果已追加到主任务".into(), anim_tick));
        None
    } else {
        // Admitting from the child view: scratch panels keep the parent row
        // out of the child's queue panel; the switch rebuilds it anyway.
        let mut scratch_queue = Vec::new();
        let mut scratch_images = Vec::new();
        if !crate::queue_admitter::handle_queue(
            &text,
            admit_tx,
            admit_st,
            &mut scratch_queue,
            &mut scratch_images,
            parent,
            turn,
        ) {
            *mode_flash = Some((
                crate::queue_admitter::QUEUE_SUBMIT_FAILED_FLASH.to_string(),
                anim_tick,
            ));
            return None;
        }
        *mode_flash = Some(("subtask 结果已追加，正在返回主任务".into(), anim_tick));
        Some(crate::task::TaskPick::Resume(parent.to_string()))
    }
}

#[cfg(test)]
#[path = "app_loop_actions_subtask_tests.rs"]
mod subtask_append_tests;

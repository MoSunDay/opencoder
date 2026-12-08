//! `/task` session-switch helpers extracted from `app.rs`'s `run_app` event
//! loop. Kept in a separate module from `app_loop` so that file stays under the
//! 400-line new-file cap; this module holds the larger `TaskOutcome` arms.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use opencoder_core::{resolve_agent, Config};
use opencoder_llm::ChatStream;
use opencoder_session::{SessionState, SharedCancel};
use opencoder_store::{Delivery, Store, SubagentStatus, SubagentTaskRecord};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::app_helpers::sys_tokens_for;
use crate::chat::ChatView;
use crate::task::TaskPicker;
use crate::theme;
use crate::worker::{
    gate_clear_all, rebind_session, spawn_task, ChildRuntimeHandles, ClearAllGate, UiCmd, UiEvent,
};
use crate::TuiOpts;

/// Runtime and display state produced by a fully prepared task switch.
///
/// The caller installs this only after the new worker is ready. In particular,
/// `config` and `client` come from the same `SessionState`, so later model and
/// Provider operations cannot accidentally use the previous task's snapshot.
pub(crate) struct TaskSwitchState {
    pub config: Config,
    pub client: Arc<dyn ChatStream>,
    pub shared_model: String,
    pub model_overrides: Option<opencoder_store::SessionModelOverrides>,
    pub model: String,
    pub compaction_threshold: u64,
    pub context_limit: u64,
    /// The switched-to session's subtask registry, read once with its other
    /// rows. The caller hands it to `maybe_spawn_watcher_with_registry` so
    /// the post-switch re-arm costs no extra `harness_runtime` round-trip.
    pub registry: Vec<opencoder_core::harness::SubtaskRef>,
    /// Join handle of the freshly spawned worker. The caller installs it as
    /// the live worker so `finish` joins the RIGHT task at exit: the handle
    /// from startup is already finished after a switch, so awaiting it let
    /// the active worker — possibly mid-write — be torn down by process exit.
    pub worker: tokio::task::JoinHandle<()>,
}

fn task_switch_state(session: &SessionState) -> TaskSwitchState {
    TaskSwitchState {
        config: session.config.clone(),
        client: session.client.clone(),
        shared_model: crate::model_scope::shared_model(&session.config, session.model_overrides()),
        model_overrides: session.model_overrides().cloned(),
        model: session.effective_model(),
        compaction_threshold: session.config.compaction.context_threshold,
        context_limit: session.effective_context_limit(),
        registry: Vec::new(),
        // Placeholder until the worker is spawned below; every success path
        // overwrites it before `switch_state` is returned.
        worker: tokio::spawn(async {}),
    }
}

/// The `TaskOutcome::Pick(pick)` arm: perform a session switch. Builds a new
/// `SessionState` (New or Resume), spawns a fresh worker for it, saves the
/// current session's UI snapshot and restores (or initialises) the target
/// session's, rebuilds the chat transcript, resets input/cursor/history, calls
/// `rebind_session` to swap the live channels, and re-syncs the sticky skill.
///
/// Switching is a PURE data load: `resume` (no subagent replay) so the switch
/// never blocks on re-running children; pending Running/Cancelled tasks stay
/// as-is and the runner's `replay_cancelled_tasks` picks them up on the next
/// user turn (cancellable, with spinner). A hint marker is pushed instead.
///
/// Returns `Result` (not `()`) because the body uses `?` to propagate errors
/// from `resolve_agent` / `resume`; the caller propagates with `?`.
/// The outer match's post-arm `continue` stays inline in `run_app`.
/// Carry the current session's Shared choice and effective named providers into
/// a new task while loading other settings from disk. An empty Shared label is
/// only a compatibility fallback for views created before session metadata was
/// tracked. The returned config is in-memory; creating a task writes no config.
fn new_task_config(mut loaded: Config, active: &Config, shared_model: &str) -> Config {
    loaded.model = if shared_model.is_empty() {
        active.model.clone()
    } else {
        shared_model.to_string()
    };
    loaded.providers = active.providers.clone();
    loaded
}

/// A configured client snapshots its provider routing table. Build the fresh
/// task's client from the same config as its session instead of cloning the old
/// task's snapshot. Construction happens before the old task is cancelled.
fn new_task_client(config: &Config) -> Result<Arc<dyn ChatStream>> {
    let endpoint = crate::app_helpers::startup_endpoint(config)?;
    let client = opencoder_llm::ChatClient::from_config(config, &endpoint)?;
    Ok(Arc::new(client))
}

/// A new task follows the TUI launch selection. Runtime state such as a Codex
/// thread ID belongs to the previous task and is never copied here.
fn new_task_harness(
    default: opencoder_core::harness::Harness,
    opts: &TuiOpts,
) -> opencoder_core::harness::HarnessRuntime {
    opencoder_core::harness::fresh_runtime(
        default,
        opts.harness,
        opts.envs.clone(),
        opts.model.clone(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn switch_session(
    pick: crate::task::TaskPick,
    opts: &TuiOpts,
    explicit_model: &Option<String>,
    cmd_tx: &mut mpsc::Sender<UiCmd>,
    evt_rx: &mut mpsc::Receiver<UiEvent>,
    workdir: &Path,
    config: &Config,
    client: &Arc<dyn ChatStream>,
    store: &Arc<dyn Store>,
    session_states: &mut std::collections::HashMap<String, crate::session_ui::SessionUiState>,
    running: &mut bool,
    chat: &mut ChatView,
    history: &mut Vec<String>,
    scroll: &mut u32,
    follow: &mut bool,
    queue_scroll: &mut u32,
    sys_tokens: &mut u64,
    queue_items: &mut Vec<(i64, String)>,
    active_skill: &mut Option<String>,
    active_skill_body: &mut Option<String>,
    session_id: &mut String,
    input: &mut String,
    cursor_idx: &mut usize,
    hist_idx: &mut Option<usize>,
    cancel: &mut CancellationToken,
    turn_cancel: &mut SharedCancel,
    child_runtime: &mut ChildRuntimeHandles,
    skill_handle: &mut Arc<Mutex<Option<String>>>,
    question_hub: &mut Arc<opencoder_session::QuestionHub>,
    // Ask sender of the OLD session's sidecar actor. Dropped here (the actor
    // then drains and exits) and replaced by a fresh actor bound to the new
    // session — sidecar history never crosses sessions.
    sidecar_ask: &mut mpsc::Sender<crate::sidecar_ui::SidecarCmd>,
) -> Result<TaskSwitchState> {
    let started = Instant::now();
    let (mut new_session, pending_replay, target_reads) = match &pick {
        crate::task::TaskPick::Remote(remote) => (
            crate::remote::create(
                remote.clone(),
                config.clone(),
                client.clone(),
                store.clone(),
                workdir,
            )
            .await?,
            0,
            SwitchPrefetch::default(),
        ),
        crate::task::TaskPick::New => {
            let new_session_id = opencoder_session::runner::new_id();
            let new_config = new_task_config(
                Config::load(workdir).unwrap_or_else(|_| config.clone()),
                config,
                &chat.shared_model,
            );
            let new_client = new_task_client(&new_config)?;
            let agent_name = crate::fresh_agent_name(opts, &new_config);
            let new_agent = resolve_agent(&agent_name).context("agent")?;
            let mut sess = SessionState::new(
                new_session_id,
                new_agent,
                new_config,
                new_client,
                workdir.to_path_buf(),
            )
            .with_store(store.clone());
            sess.inherit_model_overrides(chat.model_overrides.as_ref());
            sess.harness = new_task_harness(sess.harness.harness, opts);
            sess.harness.literal_mentions = true;
            // Opening a new task is not itself work: the session row stays
            // unwritten until the first input is persisted (the session
            // layer's lazy creation). An untouched task therefore never
            // appears in /task, and a model request is always preceded by
            // the row it belongs to.
            (sess, 0, SwitchPrefetch::default())
        }
        crate::task::TaskPick::Resume(id) => {
            let new_config = Config::load(workdir).unwrap_or_else(|_| config.clone());
            // Pure load — NO replay here: replaying each pending child could
            // serially block the UI for minutes (per-child replay timeout is
            // minutes-scale). `replay_cancelled_tasks` on the next user turn
            // owns that work instead.
            let loaded = load_session_for_switch(store, id, new_config, client, workdir).await?;
            (loaded.session, loaded.pending, loaded.reads)
        }
        crate::task::TaskPick::Fork(id) => {
            // Clone the selected session (meta + messages) into a fresh id,
            // then resume it like any other stored session so the worker
            // starts with the copied conversation context.
            anyhow::ensure!(
                store
                    .harness_runtime(id)
                    .await?
                    .is_none_or(|r| r.remote.is_none()),
                "Remote tasks cannot be forked locally"
            );
            let new_id = opencoder_session::fork::fork_session(store.as_ref(), id).await?;
            let new_config = Config::load(workdir).unwrap_or_else(|_| config.clone());
            let loaded =
                load_session_for_switch(store, &new_id, new_config, client, workdir).await?;
            (loaded.session, loaded.pending, loaded.reads)
        }
    };
    let load_ms = elapsed_ms(started);
    let client_started = Instant::now();
    if new_session.harness.remote.is_none() {
        // Resume first to learn the durable model, then construct the client
        // from the restored active mode's effective config. An explicit
        // process-level selection still wins below — for New as much as for
        // Resume/Fork, so the previous task's Shared pick never overrides a
        // `--model` launch. No old-task cancellation or worker replacement
        // happens until every fallible step succeeds.
        let mut client_config = new_session.effective_config();
        if let Some(model) = explicit_model {
            client_config.apply_explicit_model(model);
        }
        let new_client = new_task_client(&client_config)?;
        crate::app_helpers::reapply_session_model(&mut new_session, explicit_model).await?;
        new_session.client = new_client;
    }
    let client_ms = elapsed_ms(client_started);
    let mut switch_state = task_switch_state(&new_session);
    if !chat.remote {
        cancel.cancel();
    }
    let _ = cmd_tx.try_send(UiCmd::Quit);
    let remote = new_session.harness.remote.clone();
    let new_session_id = new_session.id.clone();
    let new_cancel = CancellationToken::new();
    let new_session = new_session.with_cancel(new_cancel.clone());
    // Mirror `cancel`: the switched session's parent turn-cancel handle must
    // point at the new session so the TUI `>` steer button can interrupt it.
    let new_turn_cancel = new_session
        .turn_cancel
        .clone()
        .unwrap_or_else(|| Arc::new(Mutex::new(CancellationToken::new())));
    // The new session's question hub becomes the live one: attach it and
    // rebind the app-loop pointer (pending dialogs were cleared by the caller).
    new_session.question_hub.attach();
    *question_hub = new_session.question_hub.clone();
    let new_child_runtime = ChildRuntimeHandles::from_session(&new_session);
    let new_skill_handle = new_session.skill_prompt.clone();
    let resumed_messages = match &pick {
        crate::task::TaskPick::Resume(_) | crate::task::TaskPick::Fork(_) => {
            new_session.messages.clone()
        }
        crate::task::TaskPick::New | crate::task::TaskPick::Remote(_) => Vec::new(),
    };
    let (ntx, nrx) = mpsc::channel::<UiEvent>(crate::worker::UI_EVENT_CAPACITY);
    let (n_cmd_tx, n_cmd_rx) = mpsc::channel::<UiCmd>(64);
    // Capture the persisted requirement before `new_session` is moved into
    // the worker task; applied after the transcript rebuild below.
    let new_requirement = new_session.requirement.clone();
    let session_for_worker = new_session;
    let agent_name_for_tokens = session_for_worker.agent.name.clone();
    let workdir_for_tokens = session_for_worker.working_dir.clone();
    // Fresh sidecar actor for the incoming session: drop the old sender (the
    // old actor exits once it drains) and spawn against the NEW session with
    // the NEW worker's event channel, before that channel/session move.
    *sidecar_ask =
        crate::sidecar_ui::spawn_actor(&session_for_worker, ntx.clone(), Some(store.clone()));
    switch_state.worker = spawn_task(session_for_worker, n_cmd_rx, ntx);
    // Σ subtask registry tokens of the session being switched AWAY from
    // (`session_id` is still the old id here): the dormant-growth baseline
    // stored in its snapshot for the restore floor.
    let away_registry_started = Instant::now();
    let subtask_seen = crate::subtask_registry::sum_tokens(
        &crate::remote::subtasks::load_registry(store, session_id)
            .await
            .unwrap_or_default(),
    );
    let away_registry_ms = elapsed_ms(away_registry_started);
    // Save current session's UI state before switching.
    session_states.insert(
        session_id.clone(),
        crate::session_ui::SessionUiState::snapshot(
            *running,
            chat,
            history,
            *scroll,
            *follow,
            *queue_scroll,
            *sys_tokens,
            queue_items,
            active_skill,
            active_skill_body,
            subtask_seen,
        ),
    );
    // Restore or create the target session's UI state.
    let restored = session_states.remove(&new_session_id);
    // Authoritative subtask registry of the session being switched TO: the
    // restore floor and the [sub x/x] badge recompute from it, never from a
    // possibly-stale snapshot. It is the `harness_runtime` row the switch
    // already read (`SwitchPrefetch::registry`), so no second read here.
    let subtask_registry = target_reads.registry;
    // Always rebuild the chat transcript from the
    // store on switch-back. A cached snapshot can
    // be stale -- background subagents may have
    // progressed or completed while the session
    // was dormant, so replaying from store
    // ensures the latest state is shown.
    let replay_started = Instant::now();
    *chat = match &pick {
        crate::task::TaskPick::Resume(_) | crate::task::TaskPick::Fork(_) => {
            crate::session_ui::replay_into_chat_with(
                &agent_name_for_tokens,
                &resumed_messages,
                store,
                &new_session_id,
                // Floor with the live view's accumulated cost so [tok cost]
                // never regresses across the switch-back replay. Subtask
                // folds recorded while the session was dormant are added on
                // top via the snapshot's switch-away baseline.
                match &restored {
                    Some(state) => crate::session_ui::subtask_restore_floor(
                        state.chat.tokens_total,
                        state.subtask_tokens_seen,
                        crate::subtask_registry::sum_tokens(&subtask_registry),
                    ),
                    None => crate::subtask_registry::sum_tokens(&subtask_registry),
                },
                target_reads.meta,
                target_reads.tasks,
            )
            .await
        }
        crate::task::TaskPick::New | crate::task::TaskPick::Remote(_) => ChatView {
            agent: crate::terminal_text::sanitize_single_line(&agent_name_for_tokens).into_owned(),
            ..Default::default()
        },
    };
    let replay_ms = elapsed_ms(replay_started);
    chat.remote = remote.is_some();
    chat.shared_model = switch_state.shared_model.clone();
    chat.model_overrides = switch_state.model_overrides.clone();
    chat.model = switch_state.model.clone();
    if let Some(binding) = &remote {
        chat.agent = binding.label();
    }
    // Sidecar focus + panel state never survive a switch: the rebuilt
    // transcript belongs to the new session, whose sidecar actor starts with
    // an empty conversation.
    chat.sidecar_focus = false;
    chat.sidecar = None;
    // Restore UI interaction state from cache,
    // or initialise fresh for a new session.
    let mut pending_ms = None;
    if let Some(st) = restored {
        *history = st.history;
        *scroll = st.scroll;
        *follow = st.follow;
        *queue_scroll = st.queue_scroll;
        *sys_tokens = st.sys_tokens;
        chat.steer_items = st.chat.steer_items.clone();
        *queue_items = st.queue_items;
        *active_skill = st.active_skill;
        *active_skill_body = st.active_skill_body;
    } else {
        // First visit this run: start from a blank per-session UI state --
        // including composer input history (the cached branch restores it
        // from the snapshot; skipping it here leaked the previous session's
        // history into a freshly opened one).
        *history = Vec::new();
        *scroll = 0;
        *follow = true;
        *queue_scroll = 0;
        *sys_tokens = sys_tokens_for(&agent_name_for_tokens, &workdir_for_tokens, None);
        // Two independent reads of the same table: issue them together (the
        // store serves reads concurrently) and keep each one's own fallback.
        let pending_started = Instant::now();
        let (steer, queue) = tokio::join!(
            store.pending_inputs(&new_session_id, Delivery::Steer),
            store.pending_inputs(&new_session_id, Delivery::Queue),
        );
        pending_ms = Some(elapsed_ms(pending_started));
        chat.steer_items = crate::queue_panel::pending_mirror(steer.unwrap_or_default());
        *queue_items = crate::queue_panel::pending_mirror(queue.unwrap_or_default());
        *active_skill = None;
        *active_skill_body = None;
    }
    // Authoritative [sub x/x] recompute from the registry loaded above: a
    // dormant session's snapshot counters can lag behind watcher writebacks
    // (and a first visit has no snapshot at all).
    chat.subtask_done = crate::subtask_registry::done_count(&subtask_registry);
    chat.subtask_total = subtask_registry.len() as u32;
    switch_state.registry = subtask_registry;
    // Pending subagents exist: surface a hint marker instead of blocking on
    // eager replay.
    if let Some(text) = pending_replay_hint(pending_replay) {
        chat.push_marker(Line::from(Span::styled(
            text,
            Style::default().fg(theme::warn_color()),
        )));
    }
    // Restore the annotation from the persisted requirement (mirrors the
    // startup path in app.rs) so reopening /ann doesn't seed-and-overwrite
    // with first_prompt. Placed after the snapshot restore so the persisted
    // requirement always wins; `None` for TaskPick::New correctly leaves
    // the annotation unset.
    chat.annotation_text = new_requirement;
    *running = false; // chat rebuilt from store on switch-back
    input.clear();
    *cursor_idx = 0;
    *hist_idx = None;
    rebind_session(
        cmd_tx,
        evt_rx,
        session_id,
        cancel,
        turn_cancel,
        child_runtime,
        n_cmd_tx,
        nrx,
        new_session_id,
        new_cancel,
        new_turn_cancel,
        new_child_runtime,
    );
    // The freshly-spawned worker starts with no
    // skill prompt; re-sync the sticky skill so a
    // resumed session's active skill actually
    // applies to its turns.
    *skill_handle = new_skill_handle;
    if let Some(body) = &*active_skill_body {
        *skill_handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(body.clone());
    }
    // Only ids and counters: never a title, prompt or message content.
    tracing::debug!(
        target_session_id = %session_id,
        load_ms,
        client_ms,
        away_registry_ms,
        replay_ms,
        pending_ms,
        total_ms = elapsed_ms(started),
        subagents = switch_state.registry.len(),
        blocks = chat.blocks.len(),
        "task switch timing"
    );
    Ok(switch_state)
}

/// Milliseconds since `from`, saturating at `u64::MAX` for a clock that
/// (impossibly) exceeds it — a timing field must never panic the switch.
fn elapsed_ms(from: Instant) -> u64 {
    u64::try_from(from.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The `TaskOutcome::ClearAll { keep_session_id }` arm: wipe every task
/// session except `keep_session_id`. Refused while a turn / subagent is in
/// flight (the running child session would FK-violate on its next append); on
/// success or failure a marker is pushed to the chat and the picker's session
/// list is refreshed. Returns `()` -- no `?`, no break/continue; the outer
/// match's post-arm `continue` stays inline in `run_app`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_clear_all(
    keep_session_id: String,
    running: bool,
    task_picker: &mut Option<TaskPicker>,
    chat: &mut ChatView,
    store: &Arc<dyn Store>,
) {
    // Refuse while a turn / subagent is in flight: a running
    // subagent's child session is still being written to, and
    // clearing would FK-violate its next append. Retry at idle.
    match gate_clear_all(running) {
        ClearAllGate::SkipRunning => {
            if let Some(p) = task_picker.as_mut() {
                p.reset_confirmation();
            }
            chat.push_marker(Line::from(Span::styled(
                "[task] clear busy \u{2014} retry when idle (subagents still running)",
                Style::default().fg(theme::warn_color()),
            )));
        }
        ClearAllGate::Run => {
            let before = task_picker
                .as_ref()
                .map(|p| p.deletable_count())
                .unwrap_or(0);
            match store.clear_other_sessions(&keep_session_id).await {
                Ok(n) => {
                    let sessions = store
                        .list_sessions(&opencoder_store::SessionFilter::default())
                        .await
                        .unwrap_or_default();
                    if let Some(p) = task_picker.as_mut() {
                        p.reset_sessions(sessions);
                    }
                    chat.push_marker(Line::from(Span::styled(
                        format!("[/task] cleared {n} of {before} task(s)"),
                        Style::default().fg(theme::ok_color()),
                    )));
                }
                Err(e) => {
                    if let Some(p) = task_picker.as_mut() {
                        p.reset_confirmation();
                    }
                    chat.push_marker(Line::from(Span::styled(
                        format!("[/task] clear failed: {e:#}"),
                        Style::default().fg(theme::err_color()),
                    )));
                }
            }
        }
    }
}

/// Store rows one `/task` switch (Resume/Fork) needs for the target session,
/// read once and reused by every later step: the remote probe and resume
/// consume them here, the transcript rebuild and the watcher re-arm consume
/// them after the switch. A fresh or remote task carries no local rows and
/// uses `Default`.
#[derive(Default)]
pub(crate) struct SwitchPrefetch {
    pub meta: Option<opencoder_store::SessionMeta>,
    /// `harness_runtime(id)`'s subtask registry: the `[sub x/x]` badge
    /// recompute, the restore floor and the watcher re-arm all read it.
    pub registry: Vec<opencoder_core::harness::SubtaskRef>,
    pub tasks: Vec<SubagentTaskRecord>,
}

/// A fully loaded switch target: the resumed session, the pending-replay hint
/// count and the rows the switch already read (see [`SwitchPrefetch`]).
pub(crate) struct SwitchedSession {
    pub session: SessionState,
    pub pending: usize,
    pub reads: SwitchPrefetch,
}

/// Pure-data load for a `/task` switch (Resume/Fork): rebuilds the target
/// session via [`opencoder_session::resume::resume_with_prefetch`] WITHOUT
/// replaying pending subagents. Pending (Running/Cancelled) children stay
/// untouched — the runner's `replay_cancelled_tasks` picks them up on the
/// next user turn (cancellable, with spinner feedback), so the switch itself
/// never blocks on serial LLM re-runs.
///
/// The target's session row, harness runtime and subagent records are read
/// exactly once (the same reads used to be repeated by the remote probe, the
/// resume, the transcript replay and the registry recompute). The remote
/// probe runs BEFORE the local resume; its failure must carry the same
/// switch + session context so the error chain names the path that failed.
pub(crate) async fn load_session_for_switch(
    store: &Arc<dyn Store>,
    id: &str,
    config: Config,
    client: &Arc<dyn ChatStream>,
    workdir: &Path,
) -> Result<SwitchedSession> {
    // One read of each row the switch needs, in the order the old path read
    // them (runtime, then the session row) so an error chain is unchanged.
    let runtime = store.harness_runtime(id).await?;
    let meta = store.get_session(id).await?;
    let registry = runtime
        .as_ref()
        .map(|runtime| runtime.subtasks.clone())
        .unwrap_or_default();
    if let Some(session) = crate::remote::load_with(
        id,
        runtime.clone(),
        meta.clone(),
        config.clone(),
        client.clone(),
        store.clone(),
        workdir,
    )
    .await
    .with_context(|| format!("task switch remote load for session {id}"))?
    {
        // A remote bookmark never runs local children, so its card list is
        // empty by construction; the session row it did read still feeds the
        // transcript rebuild.
        return Ok(SwitchedSession {
            session,
            pending: 0,
            reads: SwitchPrefetch {
                meta,
                registry,
                tasks: Vec::new(),
            },
        });
    }
    // `list_subagent_tasks` is indexed on (parent_session_id, seq); one read
    // both counts the hint and feeds resume + the transcript replay — the
    // replay itself is deferred by design.
    let tasks = store.list_subagent_tasks(id).await.unwrap_or_default();
    let pending = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                SubagentStatus::Running | SubagentStatus::Cancelled
            )
        })
        .count();
    let session = opencoder_session::resume::resume_with_prefetch(
        store.clone(),
        id,
        config,
        client.clone(),
        workdir.to_path_buf(),
        opencoder_session::ResumePrefetch {
            meta: meta.clone(),
            harness_runtime: runtime,
            subagent_tasks: Some(tasks.clone()),
        },
    )
    .await
    .with_context(|| format!("task switch resume for session {id}"))?;
    Ok(SwitchedSession {
        session,
        pending,
        reads: SwitchPrefetch {
            meta,
            registry,
            tasks,
        },
    })
}

/// Log a failed `/task` switch and build the user-visible flash text. Only
/// the picked session id and the error chain are logged — never a title,
/// prompt or message content.
pub(crate) fn switch_error(pick: &crate::task::TaskPick, error: &anyhow::Error) -> String {
    let rendered = format!("{error:#}");
    match pick {
        crate::task::TaskPick::Resume(id) | crate::task::TaskPick::Fork(id) => {
            tracing::warn!(session_id = %id, error = %rendered, "task switch failed");
        }
        _ => tracing::warn!(error = %rendered, "task switch failed"),
    }
    rendered
}

/// Marker line text shown after a switch when `n` subagents are pending
/// replay. `None` (callers skip the marker) when nothing is pending. Echoes
/// the picker's `⊗ N replay pending` badge so both surfaces agree.
pub(crate) fn pending_replay_hint(n: usize) -> Option<String> {
    if n == 0 {
        return None;
    }
    Some(format!(
        "[task] {n} subagent(s) replay pending \u{2014} resume on next message"
    ))
}

#[cfg(test)]
#[path = "app_task/tests.rs"]
mod tests;

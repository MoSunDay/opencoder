pub mod agent_pools;
pub mod bash_guard;
pub mod compaction;
pub mod control_cmd;
pub mod dangling_tools;
pub mod event_sink;
pub mod fork;
pub mod handoff;
pub mod harness;
pub mod mcp;
pub mod mention_resolve;
pub mod model;
pub mod model_switch;
pub mod process;
pub mod prompt;
pub mod resume;
pub mod resume_helpers;
pub mod resume_replay;
pub mod resume_replay_child;
pub mod runner;
pub mod skill_context;
pub mod skill_lifecycle;
pub mod skill_resolve;
pub mod streamline;
pub mod subagent_steer_gate;
#[cfg(test)]
pub(crate) mod test_env;
pub mod tool_guard;
pub mod tools;

pub use control_cmd::{
    apply as apply_control_cmd, clear_seed_text, consumed_echo_text, is_clear_context_handoff,
    is_clear_context_seed, parse as parse_control_cmd, seed_message, split_control_prefix,
    ControlCmd,
};
pub use event_sink::{run_flusher, spawn_checked_event_flusher, spawn_event_flusher, EventSink};
pub use model::PendingModelPersist;
pub use model_switch::{
    drain_round_boundaries, mode_from_key, pending_model_switches, queue_config_reload,
    queue_model_switch, ModelSwitchQueue, RoundBoundary,
};
pub use resume::{
    generate_title, resume, resume_deferred, resume_with_prefetch, ResumePrefetch, ResumeRepairs,
};
pub use resume_replay::resume_and_replay;
pub use runner::bg_shell::{
    cancel_all_bg_shells, cancel_bg_shell, get_live_bg_shell, list_live_bg_shells,
};
pub use runner::{run, run_once, run_with_images, run_with_registry, SessionEvent};
// Sidecar (TUI `/sidecar`): temporary Q&A loop over a context snapshot.
// Zero persistence; cost flows to the parent as tagged `SidecarUsage` frames.
pub use runner::sidecar::{
    new_conv, new_conv_from, parse_sidecar_question, run_sidecar_turn, SidecarConv, SidecarTurn,
};
pub use subagent_steer_gate::{SteerReservation, SubagentSteerGate};
pub use tools::question::QuestionHub;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use opencoder_core::{message::now_ms, Agent, Config, Message, Role};
use opencoder_llm::ChatStream;
use opencoder_store::{SessionMeta, Store};
use tokio_util::sync::CancellationToken;

/// Shared, resettable cancellation token used for turn-level interrupts.
/// Wrapping in `Mutex<CancellationToken>` allows resetting after each use
/// (a bare `CancellationToken` is one-shot). The lock is held only briefly
/// (clone-check-fire), never across an `.await`.
pub type SharedCancel = Arc<Mutex<CancellationToken>>;

/// Cancel all registered child subagents. Returns `true` if at least one child
/// was cancelled (i.e. the registry was non-empty). This unblocks the parent's
/// `run_loop` by causing `run_subagent` to return early with `err("cancelled")`,
/// allowing a pending steer to be absorbed at the next turn boundary.
pub fn fire_child_cancels(child_cancels: &Arc<Mutex<HashMap<String, CancellationToken>>>) -> bool {
    let map = match child_cancels.lock() {
        Ok(m) => m,
        Err(_) => return false,
    };
    if map.is_empty() {
        return false;
    }
    for token in map.values() {
        token.cancel();
    }
    true
}

/// Fire the hard-cancel token for a single child subagent, keyed by its
/// `call_id`. Unlike `fire_child_cancels` (which cancels ALL children), this
/// targets one child so it can be stopped individually — e.g. when a task
/// timeout fires. Returns `true` if the child was found.
pub fn fire_child_cancel(
    child_cancels: &Arc<Mutex<HashMap<String, CancellationToken>>>,
    call_id: &str,
) -> bool {
    let map = match child_cancels.lock() {
        Ok(m) => m,
        Err(_) => return false,
    };
    match map.get(call_id) {
        Some(token) => {
            token.cancel();
            true
        }
        None => false,
    }
}

/// Fire the turn-level cancel token for a single child subagent, keyed by its
/// `call_id`. Unlike `fire_child_cancels` (which cascades all hard-cancel
/// tokens), this targets one child's independent turn token. Used when a
/// turn-level interrupt must break a nested subagent's current LLM/tool turn
/// without ending the parent's run loop. Returns `true` if the child was found.
pub fn fire_child_turn_cancel(
    child_turn_cancels: &Arc<Mutex<HashMap<String, SharedCancel>>>,
    call_id: &str,
) -> bool {
    // Clone the token out of the map before locking it, to avoid nested locks.
    let token = {
        let map = match child_turn_cancels.lock() {
            Ok(m) => m,
            Err(_) => return false,
        };
        match map.get(call_id) {
            Some(tc) => tc.clone(),
            None => return false,
        }
    };
    if let Ok(g) = token.lock() {
        g.cancel();
    }
    true
}

/// Fire the turn-level interrupt for the parent session's own `turn_cancel`
/// token. Unlike [`fire_child_turn_cancel`] (which targets one child by
/// `call_id`), the parent owns a single token. Used by interactive front-ends
/// (TUI `>` steer button) to interrupt the parent's current LLM/tool turn
/// WITHOUT ending the `run_loop` -- the next iteration absorbs a pending steer
/// and continues. No-op if the token is already cancelled.
pub fn fire_turn_cancel(token: &SharedCancel) {
    if let Ok(g) = token.lock() {
        g.cancel();
    }
}

pub struct SessionState {
    pub harness: opencoder_core::harness::HarnessRuntime,
    pub id: String,
    /// Persisted execution kind; independent of the selected agent or mode.
    pub(crate) session_kind: Option<String>,
    pub messages: Vec<Message>,
    pub agent: Agent,
    /// Last request/display model id (provider prefix stripped).
    pub model: String,
    /// Per-mode session-only selections. `None` preserves legacy single-model rows.
    pub(crate) model_overrides: Option<opencoder_store::SessionModelOverrides>,
    /// Full effective model used by the previous request, including provider.
    pub(crate) active_model: String,
    pub working_dir: PathBuf,
    pub config: Config,
    pub client: Arc<dyn ChatStream>,
    /// Agent-private tool dirs for the CURRENT agent (file-based agents'
    /// `current.tools` pool, or every pool under `ToolsScope::All`). Empty
    /// for builtin agents. Snapshot of [`crate::agent_pools::tools_path_for`];
    /// refreshed wherever the session agent or config changes (see
    /// [`crate::agent_pools::refresh`]). The runner hands a colon-joined
    /// copy to the bash tool so agent-private executables resolve on PATH.
    pub tools_path: Vec<PathBuf>,
    /// Agent-private skill-pool roots for the CURRENT agent (0–1 entries,
    /// empty for builtins). Snapshot of [`crate::agent_pools::skill_roots_for`];
    /// the live-session skill choke points (`skill_resolve`)
    /// discover these BEFORE the global skills dir so a `/agent`-switched
    /// session uses its own agent's skills (first-wins shadowing).
    pub skill_roots: Vec<PathBuf>,
    pub last_usage: opencoder_llm::Usage,
    /// Extra `KEY=VALUE` env pairs the runner forwards into every tool
    /// process (`ToolContext::extra_env`). Workflow-orchestrated sessions
    /// (DAG agent steps) set step-scoped contract vars here — e.g.
    /// `OPENCODER_HOW_APPEND` carries the workflow-author-declared how.md
    /// append payload. Interactive sessions keep it empty.
    pub env_passthrough: Vec<(String, String)>,
    /// Optional durable store. When set, `record` persists each new message.
    pub store: Option<Arc<dyn Store>>,
    /// Active skill instructions. NOT part of the system prompt — the LLM
    /// call ships the body ONCE per activation instead: `skill_context::
    /// deliver_body_once` attaches a `[skill loaded]` payload message to the
    /// FIRST LLM round that observes the skill and flips
    /// `skill_body_delivered`, so rounds 2..N carry no body (the marker's
    /// source path lets the model `read` the SKILL.md again when needed).
    /// `skill_context::tail_reminder` surfaces the `[active skill]` source
    /// path when no body could ship. `None` means no skill is active.
    /// Set from the TUI `$` picker. One-shot lifetime: an activation lives
    /// only for the run that triggered it — `skill_lifecycle` clears it
    /// (memory + store) when that run ends, so later runs start skill-less.
    pub skill_prompt: Arc<Mutex<Option<String>>>,
    /// One-shot body delivery ledger: flipped by
    /// `skill_context::deliver_body_once` the first time the armed body
    /// rides an LLM payload, so rounds 2..N of the run carry no skill body.
    /// Reset by every `set_skill` (new activation -> new delivery) and by
    /// the run-end clear, so a resumed/pre-set skill re-delivers once.
    skill_body_delivered: Arc<Mutex<bool>>,
    /// Names of skills currently activated via `$name` tokens. Used to
    /// unlock latent tools (ssh_pty) in the runner filter. Shares the
    /// one-shot lifetime of `skill_prompt` (cleared together at run end).
    pub active_skill_names: Arc<Mutex<HashSet<String>>>,
    /// Number of messages already persisted to `store` (loaded on resume).
    persisted_count: usize,
    /// Whether the session row has been created in the store.
    session_created: bool,
    /// The durable row exists but was created before any user text, so its
    /// `title` is still NULL; the first persisted user message backfills it.
    title_pending: bool,
    /// Set once this run backfilled `title` from the first user message: the
    /// stored title is then a placeholder, not one the user chose (see
    /// [`SessionState::title_backfilled`]).
    title_backfilled: bool,
    ts_origin: bool,
    /// Optional cancellation token. The run loop checks it at each turn
    /// boundary and stops cleanly when cancelled (web interrupt support).
    pub cancel: Option<CancellationToken>,
    /// Turn-level interrupt token. When fired, breaks the current LLM/tool
    /// turn but does NOT end the `run_loop` -- the next iteration absorbs
    /// pending steers and continues. Every session (including the parent) is
    /// constructed with a fresh token so an interactive front-end (TUI `>`
    /// steer) can interrupt the current turn and force steer absorption.
    /// `run_subagent` replaces it with a registered token for children.
    pub turn_cancel: Option<SharedCancel>,
    /// Registry of child subagent turn-cancel tokens, keyed by `call_id`.
    /// Shared (via `Arc`) with the session handle so external code (TUI event
    /// loop, web handler) can fire a specific child's turn interrupt without
    /// going through the worker task.
    pub child_turn_cancels: Arc<Mutex<HashMap<String, SharedCancel>>>,
    /// Runtime admission gates for child steers, keyed by child `call_id`.
    /// The gate makes a natural child turn completion atomic with respect to
    /// an external Enter-style steer admission.
    pub child_steer_gates: Arc<Mutex<HashMap<String, Arc<SubagentSteerGate>>>>,
    /// Admission gate owned by this session when it runs as a subagent.
    pub steer_gate: Option<Arc<SubagentSteerGate>>,
    /// Registry of child subagent hard-cancel tokens, keyed by `call_id`.
    /// Each entry is a `child_token()` derived from the parent's cancel token,
    /// so a parent double-Esc cascades to children, but a parent steer
    /// (TUI `>` or web POST /prompt) can cancel running children without
    /// ending the parent's own `run_loop`.
    pub child_cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
    /// Rendezvous for background (detached) subagents: the run loop takes a
    /// fresh receiver per run, detached tasks report frames and results
    /// through its sender (see `runner::bg`), and the run stays alive until
    /// every pending one has been delivered (`runner::bg_wait`).
    pub(crate) background: Arc<crate::runner::bg::BackgroundHub>,
    /// Optional watchdog activity pulse channel for child subagents: active
    /// long-running shell calls pulse it without emitting persisted events.
    pub(crate) activity_tx: Option<tokio::sync::mpsc::Sender<()>>,
    /// Subagent tasks this process found stuck `Running` at resume (the
    /// previous process died mid-child): resume decided to cancel each one
    /// and handed that decision back as `ResumeRepairs::cancel_task_ids`, which
    /// an interactive frontend applies off its first-frame path. Until that
    /// write lands the store still reads `Running`, so the runner must treat
    /// these ids as `Cancelled` (replayed / abandoned on the next user turn)
    /// — no live child for them can exist in this process. Empty for fresh
    /// sessions; a terminal store status always wins over this set.
    pub stuck_task_ids: HashSet<String>,
    /// Compaction summary text, persisted to the store so resume can
    /// reconstruct the compacted transcript.
    pub summary: Option<String>,
    /// Number of messages in the store that have been summarized (skipped
    /// on resume). `None` means no compaction has occurred.
    pub summary_seq: Option<i64>,
    /// Image URLs preserved across compaction, mirrored from the persisted
    /// `summary_images_json` so the in-memory state stays coherent with the
    /// store. The authoritative copy lives in the store; this field is used
    /// only for in-memory bookkeeping symmetry with `summary`/`summary_seq`.
    pub summary_images: Vec<String>,
    /// Transcript handoff boundary: number of store messages predating the
    /// reset (clear-context, legacy plan boundaries).
    /// On resume these are trimmed and the boundary marker message is
    /// re-attached. `None` = no handoff occurred.
    pub handoff_seq: Option<i64>,
    /// Display text persisted at the handoff boundary (directive payload,
    /// clear-context sentinel or seed marker). Used to reconstruct the
    /// synthetic boundary message on resume and to render the handoff card.
    pub handoff_plan: Option<String>,
    /// User-edited task description text, persisted via the /requirement
    /// slash command so it survives session resume.
    pub requirement: Option<String>,
    /// Shared question/answer rendezvous for the `question` tool: an attached
    /// frontend (TUI) resolves; the tool awaits inside the running turn.
    pub question_hub: Arc<QuestionHub>,
    /// Round-boundary changes handed over by a frontend while a turn runs:
    /// session-only model picks and persisted config reloads. The runner
    /// drains it after every completed LLM round (never before the turn's
    /// first request), so the in-flight request keeps its model and
    /// generation parameters.
    pub model_switch_queue: ModelSwitchQueue,
}

impl SessionState {
    pub fn new(
        id: impl Into<String>,
        agent: Agent,
        config: Config,
        client: Arc<dyn ChatStream>,
        working_dir: PathBuf,
    ) -> Self {
        let model_overrides = Some(opencoder_store::SessionModelOverrides::default());
        let effective =
            crate::model::effective_config_for(&config, &agent, model_overrides.as_ref());
        let model = effective.model_id().to_string();
        let active_model = effective.model.clone();
        let mut harness = opencoder_core::harness::HarnessRuntime {
            harness: opencoder_core::agent::scope::with_root_sync(
                config.agent.agents_dir.clone(),
                || opencoder_core::harness::agent_harness(&agent.name),
            ),
            ..Default::default()
        };
        // Fallible validation is performed by harness::prepare before execution.
        let _ = opencoder_core::harness::pin_agent_settings(&mut harness, &config, &agent.name);
        let (tools_path, skill_roots) =
            opencoder_core::agent::scope::with_root_sync(config.agent.agents_dir.clone(), || {
                (
                    crate::agent_pools::tools_path_for(&config, &agent.name),
                    crate::agent_pools::skill_roots_for(&agent.name),
                )
            });
        SessionState {
            harness,
            env_passthrough: Vec::new(),
            id: id.into(),
            session_kind: None,
            messages: Vec::new(),
            agent,
            model,
            model_overrides,
            active_model,
            working_dir,
            config,
            client,
            tools_path,
            skill_roots,
            last_usage: opencoder_llm::Usage::default(),
            store: None,
            skill_prompt: Arc::new(Mutex::new(None)),
            skill_body_delivered: Arc::new(Mutex::new(false)),
            active_skill_names: Arc::new(Mutex::new(HashSet::new())),
            persisted_count: 0,
            session_created: false,
            title_pending: false,
            title_backfilled: false,
            ts_origin: false,
            cancel: None,
            turn_cancel: Some(Arc::new(Mutex::new(CancellationToken::new()))),
            child_turn_cancels: Arc::new(Mutex::new(HashMap::new())),
            child_steer_gates: Arc::new(Mutex::new(HashMap::new())),
            steer_gate: None,
            child_cancels: Arc::new(Mutex::new(HashMap::new())),
            background: Arc::new(crate::runner::bg::BackgroundHub::new()),
            activity_tx: None,
            stuck_task_ids: HashSet::new(),
            summary: None,
            summary_seq: None,
            summary_images: Vec::new(),
            handoff_seq: None,
            handoff_plan: None,
            requirement: None,
            question_hub: QuestionHub::new(),
            model_switch_queue: ModelSwitchQueue::default(),
        }
    }

    /// Attach a durable store so subsequent `record` calls persist messages.
    pub fn with_store(mut self, store: Arc<dyn Store>) -> Self {
        self.store = Some(store);
        self
    }

    /// Mark that the session row already exists in the store (e.g. created
    /// externally before the run loop starts). Prevents `persist()` from
    /// auto-creating a duplicate row with conflicting metadata.
    /// Share an externally owned question hub (tests, alternate frontends).
    pub fn with_question_hub(mut self, hub: Arc<QuestionHub>) -> Self {
        self.question_hub = hub;
        self
    }

    pub fn mark_session_created(mut self) -> Self {
        self.session_created = true;
        self
    }

    /// Create the durable session row now (idempotent). Front-ends use this
    /// when the record must exist before the first message; empty rows are
    /// hidden from pickers by `SessionListItem::has_user_message`. A row
    /// created before any user text exists starts untitled, so the first
    /// persisted user message backfills `title` (`title_pending`).
    pub async fn ensure_session_row(&mut self) -> Result<()> {
        if self.session_created {
            return Ok(());
        }
        let Some(store) = self.store.clone() else {
            return Ok(());
        };
        let untitled = first_user_text(self.messages.as_slice()).is_none();
        self.create_session_row(&store).await?;
        self.title_pending = untitled;
        Ok(())
    }

    /// Mark this session as ts-owned (e.g. launched via `opencoder ts`, which
    /// allocates an id without seeding a session row). On the first `persist`
    /// the session row is written with `agent: None` / `model: None`, the
    /// ts-ownership marker that distinguishes it from normal sessions.
    pub fn ts_origin(mut self) -> Self {
        self.ts_origin = true;
        self
    }

    /// Attach a cancellation token so the run loop stops at the next turn boundary.
    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Attach a turn-level interrupt token. When fired, the current LLM/tool
    /// turn is interrupted (the `run_loop` continues to absorb pending steers
    /// rather than breaking like a hard cancel). Every session is constructed
    /// with a fresh token already set; this builder lets a caller supply a
    /// specific token it also holds a clone of (e.g. the TUI keeps a handle so
    /// the `>` steer button can fire it).
    pub fn with_turn_cancel(mut self, token: SharedCancel) -> Self {
        self.turn_cancel = Some(token);
        self
    }

    /// Set the active skill instructions (delivered ONCE per activation on
    /// the first LLM payload by `skill_context::deliver_body_once`;
    /// `body_with_source`-prefixed bodies ship their full body, bodyless
    /// ones fall back to the `[active skill]` path pointer via
    /// `tail_reminder`).
    pub fn with_skill(self, skill_prompt: String) -> Self {
        *self.skill_prompt.lock().unwrap() = Some(skill_prompt);
        self
    }

    /// Snapshot the active skill instructions (clones the inner String).
    /// One-shot: the value is only meaningful while the run that activated
    /// the skill is still in flight (see `skill_lifecycle`).
    pub fn skill_prompt_cloned(&self) -> Option<String> {
        self.skill_prompt.lock().unwrap().clone()
    }

    /// Snapshot the set of active skill names (cloned).
    pub fn active_skill_names_cloned(&self) -> HashSet<String> {
        self.active_skill_names.lock().unwrap().clone()
    }

    /// Replace the active skill names set. Called when skill tokens are
    /// resolved (TUI) or inferred (resume).
    pub fn set_active_skill_names(&self, names: HashSet<String>) {
        *self.active_skill_names.lock().unwrap() = names;
    }

    /// Update the active skill instructions in place. `None` clears the
    /// skill. One-shot semantics: whatever is set here is cleared at the end
    /// of the run that observes it (`skill_lifecycle::clear_on_run_end`).
    /// Every write also resets the one-shot body-delivery gate
    /// (`skill_context::deliver_body_once`), so a fresh activation ships its
    /// body once again on the next LLM round.
    pub fn set_skill(&self, body: Option<String>) {
        *self.skill_prompt.lock().unwrap() = body;
        *self.skill_body_delivered.lock().unwrap() = false;
    }

    /// Whether the armed skill's body has already ridden an LLM payload
    /// during this activation (`skill_context::deliver_body_once` ledger).
    pub fn skill_body_delivered(&self) -> bool {
        *self.skill_body_delivered.lock().unwrap()
    }

    /// Flip the one-shot body-delivery ledger (runner-side only; see
    /// `skill_context::deliver_body_once`).
    pub fn set_skill_body_delivered(&self, delivered: bool) {
        *self.skill_body_delivered.lock().unwrap() = delivered;
    }

    /// Apply a hot-reloaded config: swap the client, model, and config in
    /// place. The caller builds `new_client` (e.g. from the new base_url/key)
    /// so this module stays decoupled from the concrete `ChatClient`. Used by
    /// the TUI `/model` menu via `UiCmd::ReloadConfig` at the turn boundary.
    /// Also refreshes the agent pool snapshots — a reload may flip
    /// `agent.tools_scope`, move the agents root, or change the pools on disk.
    pub fn apply_config_reload(&mut self, new_cfg: Config, new_client: Arc<dyn ChatStream>) {
        self.client = new_client;
        self.config = new_cfg;
        self.reset_effective_model_label();
        self.active_model = self.effective_model();
        crate::harness::resources::invalidate_native(self);
        crate::agent_pools::refresh(self);
    }

    /// Apply a hot-reloaded config but keep the existing client. Used when
    /// the new endpoint/client cannot be constructed (e.g. missing api_key)
    /// so that at least the `model` and `config` fields stay consistent with
    /// the on-disk config — the live session keeps the old client until the
    /// next successful reload. Refreshes the agent pool snapshots all the
    /// same (see [`Self::apply_config_reload`]).
    pub fn apply_config_reload_keep_client(&mut self, new_cfg: Config) {
        self.config = new_cfg;
        self.reset_effective_model_label();
        self.active_model = self.effective_model();
        crate::harness::resources::invalidate_native(self);
        crate::agent_pools::refresh(self);
    }

    /// Push a message to the in-memory transcript AND persist it if a store is
    /// attached. Best-effort: persistence errors are logged, not fatal, so a
    /// store hiccup never kills an agent run.
    pub async fn record(&mut self, msg: Message) {
        self.messages.push(msg.clone());
        if let Err(e) = self.persist(&msg).await {
            tracing::warn!(session_id = %self.id, error = %e, "persist message failed");
        }
    }

    pub async fn record_checked(&mut self, msg: Message) -> Result<()> {
        self.messages.push(msg.clone());
        if let Err(error) = self.persist(&msg).await {
            self.messages.pop();
            return Err(error);
        }
        Ok(())
    }

    async fn persist(&mut self, msg: &Message) -> Result<()> {
        let store = match self.store.clone() {
            Some(s) => s,
            None => return Ok(()),
        };
        if !self.session_created {
            self.create_session_row(&store).await?;
        }
        match store.append_message(&self.id, msg).await {
            Ok(_) => {}
            Err(error) if opencoder_store::is_foreign_key_violation(&error) => {
                // The sessions row is gone from the storage layer's point of
                // view: another process sharing this project database deleted
                // it (`/task clear all`, web clear, `dialogs_clear`, `session
                // delete` — their gates only see the deleting process), or a
                // storage-level desync hid it from the FK probe. Without the
                // retry the running turn dies AND every later persist fails
                // too, because `session_created` stays set. Recreate the row
                // from the in-memory state and append once more; messages
                // persisted before the deletion are gone from the store.
                tracing::warn!(
                    session_id = %self.id,
                    error = %format!("{error:#}"),
                    "session row missing on append; recreating"
                );
                self.session_created = false;
                self.create_session_row(&store).await?;
                store.append_message(&self.id, msg).await?;
            }
            Err(error) => return Err(error),
        }
        self.persisted_count = self.messages.len();
        if self.title_pending {
            self.backfill_title(&store).await;
        }
        Ok(())
    }

    /// Build metadata for the durable row without changing session state.
    fn session_meta(&self) -> SessionMeta {
        let now = now_ms();
        SessionMeta {
            kind: self.session_kind.clone(),
            id: self.id.clone(),
            title: first_user_text(self.messages.as_slice()),
            agent: if self.ts_origin {
                None
            } else {
                Some(self.agent.name.clone())
            },
            model: if self.ts_origin {
                None
            } else {
                Some(self.config.model.clone())
            },
            workdir_hash: None,
            created_at: self.messages.first().map(|m| m.created_at).unwrap_or(now),
            updated_at: now,
            summary: self.summary.clone(),
            summary_seq: self.summary_seq,
            summary_images: vec![],
            handoff_seq: self.handoff_seq,
            handoff_plan: self.handoff_plan.clone(),
            skill: self.skill_prompt_cloned(),
            task_type: None,
            requirement: self.requirement.clone(),
        }
    }

    async fn write_session_row(
        &self,
        store: &Arc<dyn Store>,
        meta: &SessionMeta,
        overrides: Option<&opencoder_store::SessionModelOverrides>,
    ) -> Result<()> {
        store
            .create_session_with_model_overrides(meta, overrides)
            .await?;
        if self.harness.harness == opencoder_core::harness::Harness::Codex
            || self.harness.resource_root.is_some()
            || !self.harness.envs.is_empty()
        {
            store.set_harness_runtime(&self.id, &self.harness).await?;
        }
        Ok(())
    }

    /// Create the durable session row (`INSERT OR IGNORE`: an existing row
    /// keeps its stored metadata) and mark the session created so later
    /// persists skip straight to the append.
    async fn create_session_row(&mut self, store: &Arc<dyn Store>) -> Result<()> {
        let meta = self.session_meta();
        let overrides = self.model_overrides.clone();
        self.write_session_row(store, &meta, overrides.as_ref())
            .await?;
        self.session_created = true;
        Ok(())
    }

    /// Fill the durable row's `title` from the first user text once that text
    /// exists. A row created before any user text (the row is otherwise
    /// materialized lazily by the first persisted record, with the title set
    /// from that record) stored `title = NULL`, and no later write rewrites
    /// it. Cosmetic: a failed backfill is logged and retried on the next
    /// persist instead of failing the turn.
    async fn backfill_title(&mut self, store: &Arc<dyn Store>) {
        let Some(title) = first_user_text(self.messages.as_slice()) else {
            return;
        };
        let patch = opencoder_store::SessionPatch {
            title: Some(title),
            ..Default::default()
        };
        match store.update_session(&self.id, &patch).await {
            Ok(()) => {
                self.title_pending = false;
                self.title_backfilled = true;
            }
            Err(error) => tracing::warn!(
                session_id = %self.id,
                error = %format!("{error:#}"),
                "title backfill failed; retried on the next persist"
            ),
        }
    }

    /// Whether this run backfilled the row's `title` from the first user
    /// message (an untitled startup row). That title is a placeholder: a
    /// front-end generating a model title after the run must replace it rather
    /// than treat the row as already titled.
    pub fn title_backfilled(&self) -> bool {
        self.title_backfilled
    }

    /// Count of messages persisted to the store, accounting for any in-memory-only
    /// synthetic summary at the head. Mirrors the accounting in compaction and
    /// handoff: if a prior compaction set summary_seq, the synthetic
    /// summary message is NOT in the store, so the store count is
    /// summary_seq + (messages.len() - 1).
    pub fn store_message_count(&self) -> usize {
        // The head of the in-memory transcript may be a synthetic message that
        // is NOT in the store: a compaction summary (summary_seq) or a
        // plan->act handoff / clear-context marker (handoff_seq). In both
        // cases the true store count is `skip + len - 1`; with no synthetic
        // head every in-memory message is already persisted.
        if let Some(skip) = self.summary_seq {
            skip as usize + self.messages.len().saturating_sub(1)
        } else if let Some(skip) = self.handoff_seq {
            skip as usize + self.messages.len().saturating_sub(1)
        } else {
            self.messages.len()
        }
    }

    /// Update bookkeeping after compaction. Sets the summary metadata and
    /// adjusts `persisted_count` so subsequent `record()` calls don't try to
    /// re-append already-persisted tail messages.
    pub fn after_compaction(&mut self, summary: String, summary_seq: i64) {
        self.summary = Some(summary);
        self.summary_seq = Some(summary_seq);
        // Compaction subsumes any prior handoff boundary: clear the stale
        // handoff state so resume takes the compaction path, not the handoff
        // path (resume checks handoff_seq first).
        self.handoff_seq = None;
        self.handoff_plan = None;
        self.persisted_count = self.messages.len();
        // The model-reported usage from before the fold measures the old
        // transcript; keep it from re-triggering `should_compact` against
        // the collapsed one (which has nothing left to summarize).
        self.last_usage = opencoder_llm::Usage::default();
    }

    /// Update bookkeeping after an execution handoff. Records the handoff
    /// boundary (so resume can trim the discarded history) and clears any
    /// compaction state — handoff is the dominant reset, replacing the whole
    /// transcript.
    pub fn after_handoff(&mut self, handoff_seq: i64, handoff_plan: String) {
        self.handoff_seq = Some(handoff_seq);
        self.handoff_plan = Some(handoff_plan);
        self.summary = None;
        self.summary_seq = None;
        self.persisted_count = self.messages.len();
        // The transcript was just collapsed to a fresh start: the reported
        // usage of the discarded history is stale. Leaving it in place made
        // `should_compact` fire against the single-message handoff
        // transcript, which has nothing to summarize, and the runner then
        // killed the run with "compaction failed: transcript exceeds context
        // window but compaction found nothing to summarize".
        self.last_usage = opencoder_llm::Usage::default();
    }
}

fn first_user_text(msgs: &[Message]) -> Option<String> {
    msgs.iter()
        .find(|m| m.role == Role::User && !m.synthetic)
        .map(|m| m.text().chars().take(80).collect())
}

/// Derive the per-agent prefix-cache salt for `session`, or `None` when the
/// feature is disabled via config. The salt is `<agent_name>:<session_id>` —
/// stable across an agent's turns within a conversation so a prefix-cache
/// backend can keep growing the cached prefix turn over turn. Subagents pass
/// their own child `SessionState` (their `agent.name` is the subagent type and
/// their `id` is `sub-<ULID>`), so each subagent run gets an independent cache
/// namespace.
pub(crate) fn cache_salt_for(session: &SessionState) -> Option<String> {
    (session.config.cache_salt == Some(true))
        .then(|| format!("{}:{}", session.agent.name, session.id))
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;
pub mod loop_registry;

pub mod extensions;

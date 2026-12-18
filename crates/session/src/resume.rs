//! Session recovery: reconstruct a `SessionState` from a durable store, and
//! cheap background title generation (uses `small_model`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use opencoder_core::{resolve_agent, Config, ContentBlock, Message, Role};
use opencoder_llm::ChatStream;
use opencoder_store::{BgShellStatus, Store, SubagentStatus, SubagentTaskRecord};

use crate::SessionState;
use tokio_util::sync::CancellationToken;

/// Durable repairs a resume decided on but did not perform itself.
///
/// Produced by [`resume_deferred`] (and applied inline by [`resume`]). Both
/// repairs are idempotent and re-derived by the next resume when missed, so
/// an interactive caller may run them in the background instead of putting
/// two write transactions on its first-frame path.
#[derive(Debug, Default)]
pub struct ResumeRepairs {
    /// Subagent tasks found `Running` (the previous process died mid-child):
    /// each is marked Cancelled so the next user turn replays it.
    pub cancel_task_ids: Vec<String>,
    /// Background shells found `Running` in the store whose live process is
    /// no longer tracked by this runtime (e.g. after crash/restart): each is
    /// converged to `Cancelled`.
    pub cancel_bg_shell_ids: Vec<String>,
    /// Synthetic error `tool_result`s for dangling `tool_use` blocks, already
    /// appended to the in-memory transcript; persisted so a later resume sees
    /// a well-formed history.
    pub dangling_results: Option<Message>,
}

impl ResumeRepairs {
    pub fn is_empty(&self) -> bool {
        self.cancel_task_ids.is_empty()
            && self.cancel_bg_shell_ids.is_empty()
            && self.dangling_results.is_none()
    }

    /// Apply best-effort: every failure is logged, none is fatal.
    /// `session_id` is the resumed session -- the parent of every task in
    /// `cancel_task_ids` (the list they were read from is scoped to it).
    pub async fn apply(self, store: Arc<dyn Store>, session_id: &str) {
        for task_id in &self.cancel_task_ids {
            if let Err(error) = store.cancel_subagent_task(session_id, task_id).await {
                tracing::warn!(
                    task_id = %task_id,
                    error = %format!("{error:#}"),
                    "cancelling stuck Running subagent on resume failed; the next resume retries"
                );
            }
        }
        for bg_id in &self.cancel_bg_shell_ids {
            if let Err(error) = store
                .cancel_bg_shell(session_id, bg_id, Some("interrupted before resume"))
                .await
            {
                tracing::warn!(
                    bg_id = %bg_id,
                    error = %format!("{error:#}"),
                    "cancelling stuck Running bg_shell on resume failed; the next resume retries"
                );
            }
        }
        if let Some(synthetic) = self.dangling_results {
            if let Err(error) = store.append_message(session_id, &synthetic).await {
                tracing::warn!(
                    session_id = %session_id,
                    error = %format!("{error:#}"),
                    "persisting synthesized dangling tool_result on resume failed; the next resume retries"
                );
            }
        }
    }
}

/// Store reads a caller may already hold for the session it is about to
/// resume. A `/task` switch needs the same rows before resume runs (the
/// remote probe, the pending-replay hint and the transcript rebuild), so
/// handing them back here skips the repeat round-trips. Every field is
/// optional: `None` keeps the original store read, so a caller that holds
/// nothing passes [`ResumePrefetch::default`] and gets [`resume`]'s exact
/// behaviour.
#[derive(Default, Clone)]
pub struct ResumePrefetch {
    /// `get_session(id)` result. A row whose id does not match the resumed
    /// session is ignored and the store is read again, so a stale prefetch
    /// can never resurrect another session's metadata.
    pub meta: Option<opencoder_store::SessionMeta>,
    /// `harness_runtime(id)` result. A missing row (`None`) is not a
    /// prefetch, so it costs the original read again (rare: every session
    /// that ran a turn persists its runtime).
    pub harness_runtime: Option<opencoder_core::harness::HarnessRuntime>,
    /// `list_subagent_tasks(id)` result.
    pub subagent_tasks: Option<Vec<SubagentTaskRecord>>,
}

/// Rebuild a session from persisted history. The agent/model come from the
/// stored session metadata when available, so a resumed session keeps its
/// original configuration rather than the caller's defaults. Stuck-task and
/// dangling-tool repairs are written before returning (callers that need the
/// store consistent before their next step, such as
/// [`crate::resume_replay::resume_and_replay`], use this form).
pub async fn resume(
    store: Arc<dyn Store>,
    id: &str,
    config: Config,
    client: Arc<dyn ChatStream>,
    working_dir: PathBuf,
) -> Result<SessionState> {
    let (session, repairs) = resume_with_repairs(
        store.clone(),
        id,
        config,
        client,
        working_dir,
        ResumePrefetch::default(),
    )
    .await?;
    repairs.apply(store, id).await;
    Ok(session)
}

/// [`resume`] reusing store reads the caller already made (see
/// [`ResumePrefetch`]). The rebuilt session and the applied repairs are
/// identical to [`resume`]; only the redundant reads are skipped.
pub async fn resume_with_prefetch(
    store: Arc<dyn Store>,
    id: &str,
    config: Config,
    client: Arc<dyn ChatStream>,
    working_dir: PathBuf,
    prefetch: ResumePrefetch,
) -> Result<SessionState> {
    let (session, repairs) =
        resume_with_repairs(store.clone(), id, config, client, working_dir, prefetch).await?;
    repairs.apply(store, id).await;
    Ok(session)
}

/// [`resume`] without the repair writes: the caller owns [`ResumeRepairs`]
/// and applies them off its critical path. The in-memory transcript already
/// contains the synthesized results; only their durable echo is deferred.
pub async fn resume_deferred(
    store: Arc<dyn Store>,
    id: &str,
    config: Config,
    client: Arc<dyn ChatStream>,
    working_dir: PathBuf,
) -> Result<(SessionState, ResumeRepairs)> {
    resume_with_repairs(
        store,
        id,
        config,
        client,
        working_dir,
        ResumePrefetch::default(),
    )
    .await
}

async fn resume_with_repairs(
    store: Arc<dyn Store>,
    id: &str,
    mut config: Config,
    client: Arc<dyn ChatStream>,
    working_dir: PathBuf,
    prefetch: ResumePrefetch,
) -> Result<(SessionState, ResumeRepairs)> {
    let meta = match prefetch.meta {
        Some(meta) if meta.id == id => meta,
        _ => store
            .get_session(id)
            .await?
            .ok_or_else(|| anyhow!("session not found: {id}"))?,
    };

    let model_overrides = store.get_session_model_overrides(id).await?;
    let stored_harness = match prefetch.harness_runtime {
        Some(runtime) => Some(runtime),
        None => store.harness_runtime(id).await?,
    };
    let mut harness = stored_harness.clone().unwrap_or_default();
    if stored_harness.is_none() && store.last_message_seq(id).await? == 0 {
        harness.harness =
            opencoder_core::agent::scope::with_root_sync(config.agent.agents_dir.clone(), || {
                opencoder_core::harness::agent_harness(
                    meta.agent.as_deref().unwrap_or(&config.agent.default),
                )
            });
    }

    opencoder_core::harness::pin_agent_settings(
        &mut harness,
        &config,
        meta.agent.as_deref().unwrap_or(&config.agent.default),
    )
    .map_err(anyhow::Error::msg)?;
    // Prefer the stored model/agent so resume is faithful to the original run.
    if let Some(m) = &meta.model {
        config.model = m.clone();
    }
    let agent_name = meta.agent.as_deref().unwrap_or(&config.agent.default);
    let snapshot = harness
        .resource_root
        .as_ref()
        .map(|root| crate::harness::resources::restore_agent(root))
        .transpose()?;
    let agent = if let Some(agent) = snapshot.filter(|agent| agent.name == agent_name) {
        agent
    } else {
        harness.resource_root = None;
        opencoder_core::agent::scope::with_root_sync(config.agent.agents_dir.clone(), || {
            resolve_agent(agent_name)
        })
        .or_else(|| {
            if config.agent.agents_dir.is_none() {
                resolve_agent("act")
            } else {
                None
            }
        })
        .ok_or_else(|| anyhow!("agent not found: {agent_name}"))?
    };

    // Loading strategy:
    //  - Compaction path (summary_seq set, no handoff): load ONLY the tail
    //    after the compacted head via OFFSET. The head's surviving images are
    //    now persisted (summary_images), so the head never needs to be loaded
    //    to re-derive them -- the fix for long-session resume stalls caused by
    //    reloading + deserializing thousands of soft-deleted head messages.
    //  - Handoff / no-compaction path: full load. Handoff is an early one-time
    //    handoff transition with small data; no-compaction has nothing to skip.
    let mut messages: Vec<Message> =
        if meta.handoff_seq.is_none() && matches!(meta.summary_seq, Some(sk) if sk > 0) {
            store
                .load_messages_after(id, meta.summary_seq.unwrap())
                .await?
        } else {
            store.load_messages(id).await?
        };

    // Reconcile subagent tasks stuck in Running state — the process was
    // interrupted mid-subagent. Mark them Cancelled (not Failed): a cancelled
    // task keeps its parent tool_use open so it is replayed on the next user
    // turn (run_with_registry), rather than recording a terminal error result.
    let tasks = match prefetch.subagent_tasks {
        Some(tasks) => tasks,
        None => store.list_subagent_tasks(id).await.unwrap_or_default(),
    };
    let mut repairs = ResumeRepairs::default();
    for task in &tasks {
        if task.status == SubagentStatus::Running {
            tracing::warn!(task_id = %task.task_id, "marking stuck Running subagent as Cancelled on resume");
            repairs.cancel_task_ids.push(task.task_id.clone());
        }
    }

    // Reconcile persisted background shells stuck in Running when no matching
    // live shell exists in this runtime's in-memory registry (mirrors
    // `subagent_tasks` recovery after crash/restart).
    let bg_shells = store.list_bg_shells(id).await.unwrap_or_default();
    for shell in &bg_shells {
        if shell.status == BgShellStatus::Running {
            let alive_in_runtime =
                crate::tools::bash::bg_launch::get_for_session(id, &shell.bg_id).is_some_and(
                    |snap| snap.status == crate::tools::bash::bg_launch::BgShellStatus::Running,
                );
            if !alive_in_runtime {
                tracing::warn!(bg_id = %shell.bg_id, "marking stuck Running bg_shell as Cancelled on resume");
                repairs.cancel_bg_shell_ids.push(shell.bg_id.clone());
            }
        }
    }

    // Transcript handoff (dominant reset) and compaction are mutually exclusive
    // on resume: when a handoff boundary was persisted, trim the discarded
    // history and re-attach the synthetic boundary message; otherwise apply a
    // persisted compaction trim. Handoff wins because it replaces the whole
    // transcript, so any stale compaction metadata from the cleared history is moot.
    if let Some(hs) = meta.handoff_seq {
        if let Some(boundary_display) = &meta.handoff_plan {
            let hs = hs as usize;
            // The discarded head is still in the store; re-derive its
            // recent images and attach them to the handoff instruction so they
            // survive resume.
            let preserved_images = if hs < messages.len() {
                crate::compaction::collect_head_images(&messages[..hs])
            } else {
                Vec::new()
            };
            if hs < messages.len() {
                messages = messages[hs..].to_vec();
            } else {
                messages = Vec::new();
            }
            // Distinguish the ClearContext boundary flavours from a directive
            // handoff: the blank sentinel / last-say seed markers stored by
            // control_cmd::ClearContext.
            let mut head_msg = if crate::control_cmd::is_clear_context_handoff(boundary_display) {
                crate::control_cmd::fresh_start_message()
            } else if crate::control_cmd::is_clear_context_seed(boundary_display) {
                crate::control_cmd::seed_message(crate::control_cmd::clear_seed_text(
                    boundary_display,
                ))
            } else {
                crate::handoff::handoff_message(boundary_display)
            };
            for url in &preserved_images {
                head_msg.blocks.push(ContentBlock::Image {
                    url: url.clone(),
                    detail: None,
                });
            }
            messages.insert(0, head_msg);
        }
    } else if meta.summary_seq.is_some() {
        // Compaction path: `messages` already holds ONLY the post-compaction tail
        // (loaded via OFFSET above). Reconstruct the synthetic summary from the
        // persisted summary text + persisted summary_images, avoiding the old
        // collect_head_images call that forced a full head reload just to extract
        // a few image URLs.
        if let Some(summary_text) = &meta.summary {
            let mut summary_msg = crate::compaction::compaction_message(summary_text.clone());
            for url in &meta.summary_images {
                summary_msg.blocks.push(ContentBlock::Image {
                    url: url.clone(),
                    detail: None,
                });
            }
            messages.insert(0, summary_msg);
        }
    }

    // Reconcile dangling tool_use blocks. If the process was hard-interrupted
    // after the assistant requested tool calls but before the matching
    // tool_result messages were persisted, the transcript holds unmatched
    // `tool_use` ids -- which most OpenAI-compatible providers reject with
    // HTTP 400 on the next call. Synthesize error results for every dangling
    // call, persist them, and append them so history stays well-formed.
    // Pure logic lives in `dangling_tools` (shared with the in-process
    // safety net in `run_with_registry`); only the persistence differs.
    let replayable = crate::dangling_tools::replayable_task_ids_from_records(&tasks);
    let dangling = crate::dangling_tools::dangling_tool_use_results(&messages, &replayable);
    if !dangling.is_empty() {
        let n_dangling = dangling.len();
        let synthetic = Message {
            provider_state: None,
            display: None,
            id: crate::runner::new_id(),
            role: Role::Tool,
            blocks: dangling,
            model: None,
            agent: None,
            usage: opencoder_core::MessageUsage::default(),
            created_at: opencoder_core::message::now_ms(),
            synthetic: true,
        };
        tracing::warn!(
            session_id = id,
            count = n_dangling,
            "synthesizing error tool_result for dangling tool_use on resume"
        );
        // The durable echo (so a subsequent resume sees a well-formed
        // transcript) is a repair: written inline by `resume`, handed back
        // by `resume_deferred` for the caller to write off its critical path.
        repairs.dangling_results = Some(synthetic.clone());
        messages.push(synthetic);
    }

    let n = messages.len();
    let effective = crate::model::effective_config_for(&config, &agent, model_overrides.as_ref());
    let model = effective.model_id().to_string();
    let active_model = effective.model.clone();
    // Agent pool snapshots follow the agent the persisted session names
    // (meta.agent, config default, then act fallback) — a resumed file-agent
    // session gets its tool dirs and skill roots back.
    let tools_path = crate::agent_pools::tools_path_for(&config, &agent.name);
    let skill_roots = crate::agent_pools::skill_roots_for(&agent.name);

    // Handoff supersedes compaction: if a handoff boundary exists, any
    // residual compaction metadata (summary_seq / summary / summary_images)
    // left in the store is stale. The handoff persistence path now clears it
    // (clear_summary: true), but sessions created before that fix -- or any
    // path that sets handoff without the clear -- may still carry the residue.
    // Zero it out here so compaction's `prev_skip = summary_seq.or(handoff_seq)`
    // picks the correct handoff_seq, not a stale smaller summary_seq.
    let (summary, summary_seq, summary_images) = if meta.handoff_seq.is_some() {
        (None, None, Vec::new())
    } else {
        (
            meta.summary.clone(),
            meta.summary_seq,
            meta.summary_images.clone(),
        )
    };

    // A row that still has no title and no user text was created before any
    // input (`ensure_session_row` from a front-end that needs the row early,
    // or a startup row from versions that inserted one eagerly): keep it
    // pending so its first user message backfills the title. Any other
    // resumed row keeps the title it was persisted with.
    let title_pending = meta.title.is_none() && crate::first_user_text(&messages).is_none();
    let s = SessionState {
        env_passthrough: harness
            .envs
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        harness,
        id: id.to_string(),
        session_kind: meta.kind.clone(),
        messages,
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
        store: Some(store),
        // Restore the persisted skill. Under one-shot semantics a normally
        // COMPLETED run has already cleared `sessions.skill` (NULL row ->
        // nothing resurrects); a non-NULL value means the session crashed
        // MID-run, and the resumed run must continue the skill —
        // `skill_lifecycle::clear_on_run_end` clears it when that run ends
        // (sole exception: `abort_keeps_skill` keeps an aborted task-plan,
        // so an interrupted plan survives to be delivered after resume).
        skill_prompt: Arc::new(Mutex::new(meta.skill.clone())),
        // A restored (crash-mid-run) skill re-delivers its body ONCE on the
        // resumed run's first LLM round — the delivery gate starts unspent.
        skill_body_delivered: Arc::new(Mutex::new(false)),
        active_skill_names: Arc::new(Mutex::new(crate::resume_helpers::infer_skill_names(
            &meta.skill,
        ))),
        persisted_count: n,
        session_created: true,
        title_pending,
        title_backfilled: false,
        ts_origin: false,
        cancel: None,
        turn_cancel: Some(Arc::new(Mutex::new(CancellationToken::new()))),
        // The in-memory twin of `repairs.cancel_task_ids`: until the caller
        // applies the deferred cancel, the store still reads `Running`, so the
        // runner must consult this set to treat the task as Cancelled.
        stuck_task_ids: repairs.cancel_task_ids.iter().cloned().collect(),
        child_turn_cancels: Arc::new(Mutex::new(HashMap::new())),
        child_steer_gates: Arc::new(Mutex::new(HashMap::new())),
        steer_gate: None,
        child_cancels: Arc::new(Mutex::new(HashMap::new())),
        background: Arc::new(crate::runner::bg::BackgroundHub::new()),
        activity_tx: None,
        summary,
        summary_seq,
        summary_images,
        handoff_seq: meta.handoff_seq,
        handoff_plan: meta.handoff_plan.clone(),
        requirement: meta.requirement.clone(),
        question_hub: crate::QuestionHub::new(),
        model_switch_queue: crate::ModelSwitchQueue::default(),
    };
    Ok((s, repairs))
}

pub use crate::harness::title::generate_title;

#[cfg(test)]
mod resume_bg_shell_tests {
    use super::*;
    use opencoder_llm::MockChatClient;
    use opencoder_store::{BgShellRecord, SessionMeta, TursoStore};

    fn meta(id: &str) -> SessionMeta {
        SessionMeta {
            kind: None,
            id: id.into(),
            title: Some("bg resume".into()),
            agent: Some("act".into()),
            model: Some("m".into()),
            workdir_hash: None,
            created_at: 1,
            updated_at: 1,
            summary: None,
            summary_seq: None,
            summary_images: vec![],
            handoff_seq: None,
            handoff_plan: None,
            skill: None,
            task_type: None,
            requirement: None,
        }
    }

    fn bg_row(session_id: &str, bg_id: &str, status: BgShellStatus) -> BgShellRecord {
        BgShellRecord {
            bg_id: bg_id.into(),
            session_id: session_id.into(),
            command: "sleep 60".into(),
            workdir: "/tmp".into(),
            pid: 999_999,
            status,
            exit_code: None,
            output_path: format!("/tmp/{bg_id}.log"),
            started_at: 100,
            completed_at: None,
            summary: None,
        }
    }

    #[tokio::test]
    async fn resume_converges_stale_running_bg_shells_to_cancelled() {
        let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
        store.create_session(&meta("s-bg-resume")).await.unwrap();
        store
            .create_bg_shell(&bg_row("s-bg-resume", "bg-stale", BgShellStatus::Running))
            .await
            .unwrap();
        store
            .create_bg_shell(&bg_row("s-bg-resume", "bg-done", BgShellStatus::Completed))
            .await
            .unwrap();

        let client: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
        // Deferred path reports the repair without mutating store yet.
        let (_s, repairs) = resume_deferred(
            store.clone(),
            "s-bg-resume",
            Config::default(),
            client.clone(),
            PathBuf::from("/tmp"),
        )
        .await
        .unwrap();
        assert_eq!(repairs.cancel_bg_shell_ids, vec!["bg-stale"]);
        assert!(!repairs.is_empty());
        assert_eq!(
            store
                .get_bg_shell_in_session("s-bg-resume", "bg-stale")
                .await
                .unwrap()
                .unwrap()
                .status,
            BgShellStatus::Running
        );

        // Plain resume applies the repair inline; Completed row stays untouched.
        let _ = resume(
            store.clone(),
            "s-bg-resume",
            Config::default(),
            client,
            PathBuf::from("/tmp"),
        )
        .await
        .unwrap();
        let stale = store
            .get_bg_shell_in_session("s-bg-resume", "bg-stale")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stale.status, BgShellStatus::Cancelled);
        assert!(stale.completed_at.is_some());
        let done = store
            .get_bg_shell_in_session("s-bg-resume", "bg-done")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(done.status, BgShellStatus::Completed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resume_keeps_running_bg_shell_still_alive_in_runtime() {
        let _g = crate::tools::bg::test_registry_mutex().lock().await;
        let sid = "s-bg-resume-live";
        crate::tools::bash::bg_launch::clear_for_session(sid);
        let dir = tempfile::tempdir().unwrap();
        let ctx = opencoder_core::ToolContext {
            extra_env: vec![],
            session_id: sid.to_string(),
            message_id: "msg-bg-resume".into(),
            agent: "act".into(),
            working_dir: dir.path().to_path_buf(),
            max_output: 100_000,
            proxy: None,
            tools_path: None,
        };
        let receipt = crate::tools::bash::bg_launch::launch(
            crate::tools::bash::bg_launch::BgLaunchRequest {
                session_id: sid,
                command: "sleep 30",
                workdir: dir.path(),
                run_as: None,
                ctx: &ctx,
                parent_cancel: None,
                on_exit: None,
            },
        )
        .await
        .unwrap();

        let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
        store.create_session(&meta(sid)).await.unwrap();
        store
            .create_bg_shell(&BgShellRecord {
                bg_id: receipt.bg_id.clone(),
                session_id: sid.into(),
                command: "sleep 30".into(),
                workdir: dir.path().to_string_lossy().into_owned(),
                pid: receipt.pid,
                status: BgShellStatus::Running,
                exit_code: None,
                output_path: receipt.output_path.to_string_lossy().into_owned(),
                started_at: receipt.started_at_ms,
                completed_at: None,
                summary: None,
            })
            .await
            .unwrap();

        let client: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
        let (_s, repairs) = resume_deferred(
            store.clone(),
            sid,
            Config::default(),
            client,
            dir.path().to_path_buf(),
        )
        .await
        .unwrap();
        assert!(
            repairs.cancel_bg_shell_ids.is_empty(),
            "live in-process bg shell must not be cancelled on resume"
        );

        let _ = crate::tools::bash::bg_launch::stop_for_session(sid, &receipt.bg_id);
        crate::tools::bash::bg_launch::clear_for_session(sid);
    }
}

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use opencoder_core::{Agent, Config};
use opencoder_store::Store;
use tokio_util::sync::CancellationToken;

use super::bg::{truncate_result, TaskRef};
use super::*;
use crate::SharedCancel;

/// Build the "Valid options" list for a subagent_type rejection error, gated
/// by the same hide rule as the schema: plan mode omits 'build'
/// (read-only), and so does an act session while the task-plan skill is
/// active — the model is never told 'build' exists.
pub(super) fn valid_subagent_options(hide_build: bool) -> String {
    let mut parts: Vec<&str> = vec!["'explore' (read-only)"];
    if !hide_build {
        parts.push("'build' (full tools)");
    }
    match parts.len() {
        1 => parts[0].to_string(),
        2 => format!("{} or {}", parts[0], parts[1]),
        _ => match parts.split_last() {
            Some((last, rest)) => format!("{}, or {}", rest.join(", "), last),
            None => String::new(),
        },
    }
}

/// Everything a child run needs, captured from the parent before the child
/// future exists: the validated inputs, the child's config / client / working
/// dir, the persistence handle with the parent linkage, and the cancel tokens
/// (the child's hard-cancel token is created here so a caller can register it
/// before the body runs). Owned throughout -- no `&SessionState` borrow -- so
/// the body can run inline under `supervise` or detached elsewhere.
/// What a finished subagent body knows about its persistence, shared with the
/// dispatching caller through an `Arc<Mutex<Option<..>>>` (the same
/// snapshot-on-completion pattern as `timed_out`). The inline path embeds the
/// truncation pointer itself; the background path reads this after `supervise`
/// to fill [`super::bg::BackgroundDone`].
#[derive(Debug, Clone, Default)]
pub(crate) struct TaskOutcome {
    /// The stored alias for this task (header display).
    pub name: Option<String>,
    /// The full result was written to the store AND the parent can read it
    /// back (`task_result` in its tool allow list): only then may a
    /// truncated delivery point at `task_result`. A parent without the tool
    /// gets the plain truncation notice instead of a hint it cannot follow.
    pub persisted: bool,
}

pub(crate) struct SubagentLaunch {
    /// Stored alias generated at launch (None without a store: nothing is
    /// persisted, so there is nothing to name).
    pub name: Option<String>,
    pub agent: Agent,
    pub kind: String,
    pub prompt: String,
    pub config: Config,
    pub client: Arc<dyn ChatStream>,
    pub working_dir: PathBuf,
    pub store: Option<Arc<dyn Store>>,
    pub parent_id: String,
    /// Whether the parent's tool allow list admits `task_result`: a
    /// truncated result may only point at the readback when the parent can
    /// actually call it (otherwise the pointer names a tool it does not have).
    pub parent_readback: bool,
    pub parent_msg_id: Option<String>,
    pub parent_cancel: Option<CancellationToken>,
    pub child_cancel: CancellationToken,
    pub child_cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
    pub child_turn_cancels: Arc<Mutex<HashMap<String, SharedCancel>>>,
    pub child_steer_gates: Arc<Mutex<HashMap<String, Arc<crate::SubagentSteerGate>>>>,
}

/// Validate the `task` input against the parent's mode and snapshot the launch
/// inputs. Every rejection is the same model-visible error the body used to
/// produce when first polled. The child's hard-cancel token is derived from
/// the parent's here (a parent double-Esc cascades to the child through the
/// parent-child link); a parent without a token leaves the child on a fresh,
/// independent one.
///
/// One IO step: with a store, the session's task aliases are read once
/// (metadata-only: the result texts are never loaded) so the generated name
/// (`subagent_name::for_task`) dedupes against them. A failed read degrades
/// to an unnamed task — the launch itself never fails on it.
pub(crate) async fn prepare_launch(
    input: Value,
    call_id: &str,
    parent: &SessionState,
) -> Result<SubagentLaunch, ToolOutput> {
    let prompt = input
        .get("prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if prompt.is_empty() {
        return Err(ToolOutput::err("task requires a prompt"));
    }
    let kind = input
        .get("subagent_type")
        .and_then(|v| v.as_str())
        .unwrap_or("explore")
        .to_string();
    let plan = parent.agent.kind == AgentKind::Plan;
    let hide_build = crate::tools::hide_build_subagent(
        parent.agent.kind,
        parent.skill_prompt_cloned().as_deref(),
    );
    // Plan mode may only spawn read-only subagents: 'explore' (filesystem).
    // 'build' stays rejected so the model is never told it exists.
    if plan && kind != "explore" {
        return Err(ToolOutput::err(crate::bash_guard::plan_denial(
            "task",
            &format!(
                "requested subagent_type '{kind}' can perform implementation writes; \
                 the only valid option here is {}",
                valid_subagent_options(hide_build)
            ),
        )));
    }
    let agent = match resolve_agent(&kind) {
        Some(a) => a,
        None => {
            return Err(ToolOutput::err(format!(
                "Unknown subagent_type '{kind}'. Valid options: {}",
                valid_subagent_options(hide_build)
            )));
        }
    };
    let parent_cancel = parent.cancel.clone();
    let child_cancel = parent_cancel
        .as_ref()
        .map(|pc| pc.child_token())
        .unwrap_or_default();
    let parent_msg_id = parent
        .messages
        .iter()
        .rev()
        .find(|m| m.role == Role::Assistant)
        .map(|m| m.id.clone());
    let name = match &parent.store {
        Some(store) => match store.list_subagent_task_meta(&parent.id).await {
            Ok(tasks) => {
                let taken: HashSet<String> = tasks.iter().filter_map(|t| t.name.clone()).collect();
                Some(super::subagent_name::for_task(call_id, &taken))
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "subagent: alias dedup read failed; launching unnamed"
                );
                None
            }
        },
        None => None,
    };
    let parent_effective = parent.effective_config();
    let mut child_config = parent.config.clone();
    // Subagents resolve `ConfigMode::Shared`; propagate the parent's
    // mode-resolved `multimodal` flag so Act/Plan mode overlays are inherited
    // consistently by `explore` and `build` subagents.
    let mm = parent_effective.multimodal_enabled();
    child_config.multimodal = Some(mm);
    child_config.modes.shared.multimodal = Some(mm);
    Ok(SubagentLaunch {
        name,
        agent,
        kind,
        prompt,
        config: child_config,
        client: parent.client.clone(),
        working_dir: parent.working_dir.clone(),
        store: parent.store.clone(),
        parent_id: parent.id.clone(),
        parent_readback: parent.agent.tools.allows("task_result"),
        parent_msg_id,
        parent_cancel,
        child_cancel,
        child_cancels: parent.child_cancels.clone(),
        child_turn_cancels: parent.child_turn_cancels.clone(),
        child_steer_gates: parent.child_steer_gates.clone(),
    })
}

/// Run the child session described by `launch` to completion (or until its
/// cancel token fires), reporting through `sink`. Every child event nudges
/// `activity` so the supervisor's idle deadline resets; `timed_out` tells the
/// post-run cancelled branch whether the supervisor fired the token on a
/// timeout rather than a parent steer.
pub(crate) async fn run_subagent_body<S: SubagentSink>(
    launch: SubagentLaunch,
    call_id: String,
    registry: &HashMap<String, ToolArc>,
    sink: &S,
    activity: tokio::sync::mpsc::Sender<()>,
    timed_out: Arc<std::sync::atomic::AtomicBool>,
    outcome: Arc<Mutex<Option<TaskOutcome>>>,
) -> ToolOutput {
    let SubagentLaunch {
        name,
        agent,
        kind,
        prompt,
        config,
        client,
        working_dir,
        store,
        parent_id,
        parent_readback,
        parent_msg_id,
        parent_cancel,
        child_cancel,
        child_cancels,
        child_turn_cancels,
        child_steer_gates,
    } = launch;
    let child_session_id = format!("sub-{}", new_id());
    let steer_gate = crate::SubagentSteerGate::new();
    if let Ok(mut map) = child_steer_gates.lock() {
        map.insert(call_id.clone(), steer_gate.clone());
    }
    // The alias is known before the run starts: cancel / timeout / panic
    // exits below never reach the completion branch, and their delivery
    // headers still deserve the name.
    if let Ok(mut slot) = outcome.lock() {
        slot.get_or_insert_with(TaskOutcome::default).name = name.clone();
    }
    let preview: String = prompt.chars().take(80).collect();
    sink.emit(SessionEvent::SubagentStart {
        id: call_id.clone(),
        kind: kind.clone(),
        prompt: preview,
        child_session_id: child_session_id.clone(),
    });

    let mut child = SessionState::new(child_session_id.clone(), agent, config, client, working_dir);
    child.steer_gate = Some(steer_gate.clone());
    // The child's hard-cancel token is the one snapshotted by
    // `prepare_launch`: a child_token() of the parent's hard-cancel token, so
    // a parent double-Esc (parent cancelled) cascades to the child via the
    // parent-child link -- and the very instance a caller may have registered
    // in `child_cancels` before this body started. The child can also be
    // independently cancelled through `child_cancels` (a parent steer) without
    // ending the parent's own run_loop.
    child.cancel = Some(child_cancel.clone());
    if let Ok(mut map) = child_cancels.lock() {
        map.insert(call_id.clone(), child_cancel.clone());
    }

    // Create and register a turn-level interrupt token for the child. This
    // allows subagent steer to interrupt the current turn without ending the
    // child's run_loop. The token is shared via child_turn_cancels so
    // external code (TUI, web) can fire it by call_id.
    let turn_token: crate::SharedCancel = Arc::new(std::sync::Mutex::new(CancellationToken::new()));
    if let Ok(mut map) = child_turn_cancels.lock() {
        map.insert(call_id.clone(), turn_token.clone());
    }
    child.turn_cancel = Some(turn_token);

    // Attach the parent's store so the child's messages persist to Turso
    // under its own session id. Also record the parent-child relationship.
    if let Some(store) = &store {
        child = child.with_store(store.clone());
        // Seed the child session row so the FK on subagent_tasks resolves.
        let _ = store
            .create_session_with_model_overrides(
                &opencoder_store::SessionMeta {
                    kind: None,
                    id: child_session_id.clone(),
                    title: Some(prompt.chars().take(60).collect()),
                    agent: Some(kind.clone()),
                    model: Some(child.config.model.clone()),
                    workdir_hash: None,
                    created_at: now_ms(),
                    updated_at: now_ms(),
                    summary: None,
                    summary_seq: None,
                    summary_images: vec![],
                    handoff_seq: None,
                    handoff_plan: None,
                    skill: None,
                    task_type: Some(opencoder_store::TASK_TYPE_SUBAGENT.to_string()),
                    requirement: None,
                },
                Some(&opencoder_store::SessionModelOverrides::default()),
            )
            .await;
        // Mark the child session as already created so persist() doesn't
        // auto-create a duplicate row with conflicting metadata.
        child = child.mark_session_created();
        let rec = SubagentTaskRecord {
            task_id: call_id.clone(),
            name: name.clone(),
            parent_session_id: parent_id.clone(),
            child_session_id: child_session_id.clone(),
            parent_message_id: parent_msg_id,
            agent: kind.clone(),
            prompt: prompt.clone(),
            result: None,
            status: SubagentStatus::Running,
            ok: None,
            started_at: now_ms(),
            completed_at: None,
        };
        // Non-fatal on purpose (a duplicate task_id UNIQUE hit is the known
        // benign case), but never silent: a row that failed to land leaves
        // the task without a `task_result` readback.
        if let Err(e) = store.create_subagent_task(&rec).await {
            tracing::warn!(
                error = %e,
                task_id = %call_id,
                "subagent: task row not persisted; result readback unavailable"
            );
        }
    }

    // Forward child events to the parent sink and persist them for replay.
    let mut child_chars = String::new();
    let mut child_tools: u32 = 0;
    let child_store = store.clone();
    let child_id_for_cb = child_session_id.clone();
    let summary_chars = &mut child_chars;
    let tool_count = &mut child_tools;
    let call_id_for_cb = call_id.clone();
    let has_store = child_store.is_some();
    // Incremental child-event persistence: a single flusher task drains a
    // bounded mpsc channel and awaits `append_event` per record in emission
    // order (one consumer → DB seq stays aligned with emission order). Events
    // reach the DB as they are produced, so a hard interruption mid-subagent
    // leaves partial progress persisted (reconstruct_child_view reads
    // events_after(child, 0)) instead of losing everything. The flusher is
    // awaited before return so a normal completion flushes 100% of buffered
    // events.
    let (ev_tx, ev_rx) =
        tokio::sync::mpsc::channel::<SessionEventRecord>(crate::event_sink::CAPACITY);
    let flush_store = child_store.clone();
    // Batched, lossless drain shared with the TUI/web surfaces: deltas are
    // coalesced into one transactional append_events; non-delta events flush
    // pending deltas first; channel close triggers a final flush.
    // The flusher JoinHandle is held in an abort-on-drop guard: a force cancel of
    // the parent drops this future mid-`run_with_registry`, which would drop
    // `flusher` without aborting the task — leaving a detached task holding
    // `Arc<Store>`. The guard aborts on drop unless the normal completion path
    // takes the handle out to await it.
    let mut flusher_guard = FlushAbortOnDrop::new(tokio::spawn(crate::event_sink::run_flusher(
        flush_store,
        ev_rx,
    )));
    child.activity_tx = Some(activity.clone());
    let res = Box::pin(run_with_registry(
        &mut child,
        prompt.clone(),
        Vec::new(),
        registry,
        move |cev| {
            // Signal forward progress so the parent's idle-timeout watchdog
            // (Phase-1 reset loop in supervise.rs) resets its deadline. Every
            // SessionEvent counts as activity: a stalled child is one that
            // produces *no* events at all. `try_send` is non-blocking and the
            // signal is idempotent, so a full/closed channel is silently
            // dropped (only the most recent real activity matters).
            let _ = activity.try_send(());
            // Incremental persist: push to the ordered flusher channel. The
            // callback is sync (cannot await); `try_send` is non-blocking, so
            // it can only fail if the channel is full (slow-DB backpressure)
            // or the flusher has exited (closed). Under backpressure delta
            // fragments are silently dropped (display-only); everything else
            // is logged and dropped — same loss semantics as `EventSink::push`.
            if has_store {
                let rec = SessionEventRecord {
                    session_id: child_id_for_cb.clone(),
                    kind: cev.coarse_kind(),
                    payload: serde_json::to_value(&cev).unwrap_or(serde_json::Value::Null),
                    ts: now_ms(),
                    seq: None,
                    sse_kind: Some(cev.sse_kind().to_string()),
                };
                match ev_tx.try_send(rec) {
                    Ok(()) => {}
                    // Delta fragments are safe to drop under backpressure —
                    // the child's authoritative text lands via its messages
                    // append, so only a momentary display gap results.
                    Err(tokio::sync::mpsc::error::TrySendError::Full(rec))
                        if rec.kind == opencoder_store::EventKind::TextDelta => {}
                    Err(e) => {
                        tracing::warn!(
                            error = %e,
                            "subagent: child event channel full/closed, dropping event"
                        );
                    }
                }
            }
            match &cev {
                SessionEvent::ToolStart { .. } => *tool_count += 1,
                SessionEvent::TextDelta(t) if summary_chars.len() < 240 => {
                    summary_chars.push_str(t);
                }
                _ => {}
            }
            sink.emit(SessionEvent::SubagentChild {
                id: call_id_for_cb.clone(),
                ev: Box::new(cev),
            });
        },
    ))
    .await;
    child.activity_tx = None;

    // The callback owned `ev_tx`; once `run_with_registry` returns the closure
    // is dropped, closing the channel so the flusher drains remaining events
    // and exits. Await it so this function returns only after every event is
    // durably persisted.
    // Normal completion: take the handle out of the guard (so it is NOT aborted
    // on drop) and await it with the existing bounded timeout. The channel is
    // already closed here (the callback that owns `ev_tx` dropped when
    // `run_with_registry` returned), so the flusher drains remaining events and
    // exits; the timeout is a safety net for a pathologically slow final flush.
    if let Some(flusher) = flusher_guard.take() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(30), flusher).await;
    }

    // Close admission before removing the runtime registries. A store write
    // that reserved before a forced close will fail commit and roll itself
    // back instead of leaving a permanently pending child steer.
    steer_gate.force_close();
    if let Ok(mut map) = child_steer_gates.lock() {
        map.remove(&call_id);
    }
    // Remove the turn-cancel and cancel tokens from the parent's registries
    // now that the child has finished.
    if let Ok(mut map) = child_turn_cancels.lock() {
        map.remove(&call_id);
    }
    if let Ok(mut map) = child_cancels.lock() {
        map.remove(&call_id);
    }

    // Detect cancellation: the child's hard-cancel token fired. This happens in
    // two scenarios that must be handled differently:
    //
    //  1. Parent STEER (TUI `>` / web POST /prompt with running children): the
    //     user redirected the parent away from this subagent. Only the child
    //     token fired -- the parent's own `cancel` is intact. Make the task
    //     TERMINAL (Failed) and record a real tool_result so the transcript
    //     stays well-formed and the task is never silently replayed on resume.
    //  2. Parent HARD-ABORT (double-Esc / web POST /interrupt): the parent's
    //     `cancel` fired and cascaded to the child token. Keep the task
    //     Cancelled and leave the parent tool_use dangling (no tool_result) so
    //     run_loop skips recording the tool message and the child can be
    //     replayed on the next user turn.
    //
    // The two are distinguishable because `child.cancel` is a `child_token()`
    // of the parent's cancel: a steer cancels only the child token, while a
    // hard-abort cancels the parent token (which the child observes too).
    let cancelled = child
        .cancel
        .as_ref()
        .map(|c| c.is_cancelled())
        .unwrap_or(false);
    if cancelled {
        // D1: distinguish a *timeout* from a parent steer. Both fire the
        // child's hard-cancel token (supervise.rs fires `fire_child_cancel`
        // itself on timeout), so `child.cancel.is_cancelled()` is true in
        // either case and the parent's own cancel is intact in both. The
        // shared `timed_out` flag (set by supervise.rs synchronously before the
        // Phase-2 await) is the only way to tell them apart. Check it FIRST so
        // a timeout is reported as a timeout, not mislabelled as a steer.
        if timed_out.load(std::sync::atomic::Ordering::SeqCst) {
            const TIMEOUT_MSG: &str = "cancelled: timed out";
            if let Some(store) = &store {
                let _ = store.cancel_subagent_task(&parent_id, &call_id).await;
            }
            sink.emit(SessionEvent::SubagentEnd {
                id: call_id.clone(),
                ok: false,
                cancelled: true,
                summary: TIMEOUT_MSG.to_string(),
            });
            return ToolOutput::err(TIMEOUT_MSG);
        }
        let parent_aborted = parent_cancel
            .as_ref()
            .map(|c| c.is_cancelled())
            .unwrap_or(false);
        if !parent_aborted {
            // Neutral wording: the UI's own cancel and a parent steer share
            // the same token, so the runner cannot tell them apart here.
            const STEER_MSG: &str = "cancelled";
            if let Some(store) = &store {
                let _ = store
                    .complete_subagent_task(&parent_id, &call_id, STEER_MSG, false)
                    .await;
            }
            sink.emit(SessionEvent::SubagentEnd {
                id: call_id.clone(),
                ok: false,
                cancelled: true,
                summary: STEER_MSG.to_string(),
            });
            return ToolOutput::err(STEER_MSG);
        }
        if let Some(store) = &store {
            let _ = store.cancel_subagent_task(&parent_id, &call_id).await;
        }
        sink.emit(SessionEvent::SubagentEnd {
            id: call_id.clone(),
            ok: false,
            cancelled: true,
            summary: "(cancelled)".to_string(),
        });
        return ToolOutput::err("cancelled");
    }

    let ok = res.is_ok();
    let text = child
        .messages
        .iter()
        .rev()
        .find(|m| m.role == Role::Assistant)
        .map(|m| m.text())
        .unwrap_or_default();
    // The ONE text the store row and the parent-visible result share (see
    // `final_result_text`): the cap and its `task_result` pointer are computed
    // over exactly what gets persisted, so the pointer's line offset addresses
    // the stored text (a prefix added only on the parent side used to shift
    // it by the lines of that prefix).
    let stored = final_result_text(res.as_ref().err(), &text);

    // Record completion: prompt + result in Turso. The write result decides
    // whether a truncated delivery may promise a readback: only a successful
    // write makes the full text recoverable, so a failure degrades to the
    // plain truncation notice (logged, never silent).
    let mut persisted = false;
    if let Some(store) = &store {
        match store
            .complete_subagent_task(&parent_id, &call_id, &stored, ok)
            .await
        {
            Ok(()) => persisted = true,
            Err(e) => tracing::warn!(
                error = %e,
                "subagent: result persistence failed; the parent sees only the truncated head"
            ),
        }
    }
    // The pointer may only name `task_result` when the parent's allow list
    // admits it: a parent without the tool would be pointed at a readback it
    // cannot perform, so it gets the plain truncation notice (the row is
    // still written -- replay and the UI keep reading it).
    let persisted = persisted && parent_readback;
    if let Ok(mut slot) = outcome.lock() {
        *slot = Some(TaskOutcome {
            name: name.clone(),
            persisted,
        });
    }

    let summary_preview: String = if child_chars.is_empty() {
        text.chars().take(120).collect()
    } else {
        child_chars.chars().take(120).collect()
    };
    sink.emit(SessionEvent::SubagentEnd {
        id: call_id.clone(),
        ok,
        cancelled: false,
        summary: format!("({} tool calls) {}", child_tools, summary_preview),
    });
    // The parent transcript gets the result capped at the configured
    // size (the stored task above keeps the full text), the same cap the
    // background notification applies -- to a failure too, so a long failure
    // detail cannot flood the parent context, and over the very text that
    // was persisted, so the pointer's offset lines up with the readback.
    let pointer = persisted.then(|| TaskRef {
        task_id: call_id.clone(),
    });
    let content = truncate_result(
        &stored,
        child.config.subagent_result_max_chars(),
        pointer.as_ref(),
    );
    if ok {
        ToolOutput::ok(content)
    } else {
        ToolOutput::err(content)
    }
}

/// The final text of a finished child, shared by the store row and the
/// parent-visible result. Success: the child's own final assistant text.
/// Failure: the real failure reason instead of an opaque banner -- the
/// child's `run_loop` returns Err for hard failures (LLM error, stream ended
/// without completion, panic); `text` holds whatever final assistant text
/// the child produced (often empty on a hard crash). Both are combined so
/// the parent model can react to the actual cause.
pub(super) fn final_result_text(err: Option<&anyhow::Error>, text: &str) -> String {
    let Some(e) = err else {
        return text.to_string();
    };
    let mut s = format!("subagent failed: {e}");
    if !text.is_empty() {
        s.push_str("\n\n");
        s.push_str(text);
    }
    s
}

/// Box the body future behind `dyn Future + Send` so callers (the inline
/// `task` dispatch and a detached one alike) hold an owned, `Send` handle.
///
/// The coercion lives here rather than at the call site on purpose: the run
/// loop recurses (`task` inside the child runs the same executor), so an
/// explicit `Send` obligation on the body's opaque type arising inside the
/// executor cannot be proven while that executor is itself being checked.
/// From this function -- off the recursion path -- it resolves.
pub(crate) fn boxed_subagent_body<'a, S: SubagentSink>(
    launch: SubagentLaunch,
    call_id: String,
    registry: &'a HashMap<String, ToolArc>,
    sink: &'a S,
    activity: tokio::sync::mpsc::Sender<()>,
    timed_out: Arc<std::sync::atomic::AtomicBool>,
    outcome: Arc<Mutex<Option<TaskOutcome>>>,
) -> Pin<Box<dyn Future<Output = ToolOutput> + Send + 'a>> {
    Box::pin(run_subagent_body(
        launch, call_id, registry, sink, activity, timed_out, outcome,
    ))
}

/// RAII guard that aborts a spawned flusher task on drop. The subagent runner
/// stores its event-flusher `JoinHandle` here; on the normal completion path
/// the handle is `take()`n out and awaited, so the guard drops empty. If the
/// owning future is cancelled first, the guard still holds the handle and
/// aborts the detached task instead of leaking it (it would otherwise hold an
/// `Arc<Store>` until it noticed its channel had closed).
struct FlushAbortOnDrop {
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl FlushAbortOnDrop {
    fn new(handle: tokio::task::JoinHandle<()>) -> Self {
        Self {
            handle: Some(handle),
        }
    }
    /// Remove and return the inner handle, disarming the guard.
    fn take(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.handle.take()
    }
}

impl Drop for FlushAbortOnDrop {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            h.abort();
        }
    }
}

#[cfg(test)]
#[path = "subagent_launch_tests.rs"]
mod launch_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    /// Dropping a `FlushAbortOnDrop` that still holds its handle must abort
    /// the wrapped task — a force-cancel drops the guard mid-flight.
    #[tokio::test]
    async fn flush_guard_aborts_task_on_drop() {
        let counter = Arc::new(AtomicUsize::new(0));
        let counter_clone = counter.clone();
        let handle = tokio::spawn(async move {
            loop {
                counter_clone.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });

        {
            let _guard = FlushAbortOnDrop::new(handle);
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(
                counter.load(Ordering::SeqCst) > 0,
                "task should be incrementing before drop"
            );
        } // guard dropped → abort()

        // Give the runtime a moment to process the abort.
        tokio::time::sleep(Duration::from_millis(15)).await;
        let baseline = counter.load(Ordering::SeqCst);
        // An un-aborted task would increment ~6x in this window.
        tokio::time::sleep(Duration::from_millis(30)).await;
        let after = counter.load(Ordering::SeqCst);
        assert_eq!(
            baseline, after,
            "task must stop incrementing after abort-on-drop (was {baseline}, now {after})"
        );
    }

    /// `take()` disarms the guard so dropping it does NOT abort. The handle
    /// is returned and can be awaited to completion.
    #[tokio::test]
    async fn flush_guard_take_disarms_and_task_completes() {
        let handle = tokio::spawn(async {});
        let mut guard = FlushAbortOnDrop::new(handle);
        tokio::time::sleep(Duration::from_millis(5)).await;
        let taken = guard
            .take()
            .expect("handle must be present after construction");
        drop(guard); // disarmed — must NOT abort
                     // Awaiting must succeed — if take() had failed and drop(guard) had
                     // aborted the task, this would panic with a JoinError.
        taken.await.unwrap();
    }
}

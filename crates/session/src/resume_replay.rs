//! Subagent replay half of session recovery, split out of `resume.rs` to keep
//! each file under the 800-line cap. Re-runs child tasks an interrupted parent
//! left `Running`/`Cancelled` (cross-process via [`resume_and_replay`], or
//! in-process via [`replay_cancelled_tasks`]), backfills their `tool_result`s
//! into the parent transcript, then hands off to [`resume`].

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use opencoder_core::{Config, ContentBlock, Message, MessageUsage, Role, message::now_ms};
use opencoder_llm::ChatStream;
use opencoder_store::{Delivery, Store, SubagentStatus, SubagentTaskRecord};

use crate::SessionState;
use crate::resume::resume;
use crate::resume_replay_child::replay_child;
use tokio_util::sync::CancellationToken;

/// Replay subagent tasks stuck in `Running` for `id`, then resume the parent.
///
/// When a parent session is hard-interrupted mid-subagent, the task row is
/// left `Running` and the parent's transcript holds an unanswered `task`
/// `tool_use`. This resumes each such child from its persisted transcript,
/// runs it to completion with an empty prompt ("continue"), backfills the
/// resulting `tool_result` into the parent, and marks the task complete.
///
/// Children hold no `task` tool (see `agent.rs`), so a child can never
/// dispatch a grandchild — there is exactly one level and no recursion is
/// needed. The low-level [`resume`] is left untouched: by the time it runs,
/// no task is `Running` and every `task` `tool_use` is answered, so its
/// stuck-task and dangling-`tool_use` reconciliation paths are inert.
pub async fn resume_and_replay(
    store: Arc<dyn Store>,
    id: &str,
    config: Config,
    client: Arc<dyn ChatStream>,
    working_dir: PathBuf,
    replay_cancel: Option<CancellationToken>,
) -> Result<SessionState> {
    if store
        .harness_runtime(id)
        .await?
        .is_some_and(|r| r.harness == opencoder_core::harness::Harness::Codex)
    {
        let mut session = resume(store, id, config, client, working_dir).await?;
        session.cancel = replay_cancel;
        return Ok(session);
    }
    let candidates: Vec<SubagentTaskRecord> = store
        .list_subagent_tasks(id)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            matches!(
                t.status,
                SubagentStatus::Running | SubagentStatus::Cancelled
            )
        })
        .collect();

    // Duplicate/orphan tool_result guard: replay ONLY tasks whose `tool_use`
    // is still unanswered AND visible above any handoff/compaction boundary
    // (see `filter_replay_candidates`). Unfiltered, a task whose result is
    // already persisted (timeout path recorded it but a crash left the row
    // non-terminal; or a prior `resume_and_replay` backfilled then crashed)
    // would get a DUPLICATE tool_result, and a task dispatched below a
    // boundary would get an ORPHAN result — both are provider HTTP-400
    // rejects that permanently break the session.
    let pending = filter_replay_candidates(&store, id, candidates).await;

    // Replay each non-terminal child (Running or Cancelled), collecting results to backfill in ONE Tool
    // message -- mirrors run_loop, which batches a turn's tool results into a
    // single tool message. `list_subagent_tasks` returns rows in `seq` order,
    // so results land deterministically in dispatch order.
    let mut backfill: Vec<ContentBlock> = Vec::with_capacity(pending.len());
    for task in &pending {
        if let Some(c) = &replay_cancel {
            if c.is_cancelled() {
                break;
            }
        }
        let outcome = replay_child(
            store.clone(),
            task,
            &config,
            &client,
            &working_dir,
            replay_cancel.as_ref(),
        )
        .await;
        let (text, ok) = match outcome {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(
                    task_id = %task.task_id,
                    child = %task.child_session_id,
                    error = %e,
                    "subagent replay failed; backfilling an error result"
                );
                (format!("subagent resume failed: {e:#}"), false)
            }
        };
        let _ = store
            .complete_subagent_task(&task.parent_session_id, &task.task_id, &text, ok)
            .await;
        backfill.push(ContentBlock::ToolResult {
            tool_use_id: task.task_id.clone(),
            content: text,
            is_error: !ok,
            images: Vec::new(),
        });
    }

    // Backfill the tool_results BEFORE resuming, so resume() sees every task
    // `tool_use` as answered and does not synthesize error results for them
    // via its dangling-`tool_use` reconciliation.
    if !backfill.is_empty() {
        let tool_msg = Message {
            provider_state: None,
            display: None,
            id: crate::runner::new_id(),
            role: Role::Tool,
            blocks: backfill,
            model: None,
            agent: None,
            usage: MessageUsage::default(),
            created_at: now_ms(),
            synthetic: false,
        };
        if let Err(e) = store.append_message(id, &tool_msg).await {
            tracing::warn!(
                session_id = id,
                error = %e,
                "failed to backfill replayed tool_results; falling back to plain resume"
            );
        }
    }

    // All tasks are now complete and the task `tool_use` ids are answered, so
    // resume() reconstructs the parent cleanly.
    resume(store, id, config, client, working_dir).await
}

/// Replay-candidate guard for [`resume_and_replay`]: drop tasks whose replay
/// would corrupt the parent transcript —
///
/// (a) duplicate: the task's `tool_use` id already carries a `tool_result`
///     among the messages `resume` will show the model (timeout path recorded
///     the result but a crash left the row non-terminal, or an earlier
///     `resume_and_replay` backfilled and crashed before completion);
/// (b) orphan: a handoff/compaction boundary trimmed the dispatching
///     assistant message out of the visible tail, so a backfilled result
///     would answer a `tool_use` the provider never sees.
///
/// Both defects are provider HTTP-400 rejects. This mirrors the in-process
/// guard `replay_cancelled_tasks` applies, extended with the boundary check.
/// Dropped rows are left untouched (same semantics as that guard): a
/// `Running` row is reconciled to `Cancelled` by `resume` itself, and any
/// later `resume_and_replay` re-collects and re-filters it the same way —
/// the guard is idempotent, so a skip can never resurrect a duplicate.
async fn filter_replay_candidates(
    store: &Arc<dyn Store>,
    id: &str,
    candidates: Vec<SubagentTaskRecord>,
) -> Vec<SubagentTaskRecord> {
    if candidates.is_empty() {
        return candidates;
    }
    let visible = match store.get_session(id).await {
        Ok(Some(meta)) => crate::dangling_tools::visible_parent_tail(store, id, &meta).await,
        // Missing/unreadable meta: `resume` below surfaces the real error;
        // keep the pre-guard behavior rather than silently dropping tasks.
        _ => return candidates,
    };
    let answered = crate::dangling_tools::tool_result_ids(&visible);
    candidates
        .into_iter()
        .filter(|t| {
            let duplicate = answered.contains(t.task_id.as_str());
            let dispatch_visible = crate::dangling_tools::task_tool_use_visible(t, &visible);
            if duplicate || !dispatch_visible {
                tracing::info!(
                    task_id = %t.task_id,
                    duplicate_result = duplicate,
                    dispatch_visible,
                    "skipping subagent replay (duplicate/orphan tool_result guard)"
                );
            }
            !duplicate && dispatch_visible
        })
        .collect()
}

/// Runner-side view of a task record: `true` when the next user turn must
/// replay or abandon it. A store-`Cancelled` row always qualifies; a
/// store-`Running` row qualifies only when this process found it stuck at
/// resume (`SessionState::stuck_task_ids`) — the frontend may still be
/// applying the deferred cancel write, and no live child for such a task
/// exists in this process. Every other status is terminal and never a
/// candidate. Pure.
fn is_replay_candidate(task: &SubagentTaskRecord, stuck_task_ids: &HashSet<String>) -> bool {
    match task.status {
        SubagentStatus::Cancelled => true,
        SubagentStatus::Running => stuck_task_ids.contains(&task.task_id),
        _ => false,
    }
}

/// Replay subagent tasks the runner must treat as `Cancelled`, then mark them
/// complete.
///
/// Called from `run_with_registry` before the main loop runs, so a continued
/// session resumes each cancelled child (run to completion), backfills the
/// resulting `tool_result` into the parent transcript, and flips the task to
/// `Completed`. The model then sees [user input + subagent result] together and
/// the interrupted call is transparently resumed. No-op when there is no store
/// or no cancelled tasks (e.g. children, which hold no `task` tool).
pub async fn replay_cancelled_tasks(session: &mut SessionState, has_new_input: bool) {
    if session.harness.harness == opencoder_core::harness::Harness::Codex {
        return;
    }
    let store = match session.store.clone() {
        Some(s) => s,
        None => return,
    };
    // tool_use_ids that already have a matching tool_result in the transcript.
    // A Cancelled task whose result is already present (e.g. a timed-out
    // subagent, whose parent recorded the "timed out" tool_result) must NOT be
    // replayed — doing so would append a duplicate tool_result that providers
    // reject with HTTP 400. Shared computation (also used by
    // `resume_and_replay`'s cross-process guard and the dangling-use safety
    // net): `dangling_tools::tool_result_ids`.
    let answered = crate::dangling_tools::tool_result_ids(&session.messages);
    let cancelled: Vec<SubagentTaskRecord> = store
        .list_subagent_tasks(&session.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            // Unified visibility guard: replay only tasks whose dispatching
            // `tool_use` is visible in the CURRENT in-memory transcript — the
            // same predicate `filter_replay_candidates` applies cross-process
            // (`dangling_tools::task_tool_use_visible`, preferring
            // `parent_message_id` then falling back to scanning for the
            // ToolUse id). The old guard only checked visibility after a
            // handoff boundary; on a compaction boundary (`summary_seq` trim)
            // it let through tasks whose dispatching assistant had been
            // summarized out of the in-memory transcript, so replay backfilled
            // a `tool_result` answering a `tool_use` the provider never sees —
            // a wire-level orphan rejected with HTTP 400.
            // A store-`Running` row this process found stuck at resume counts
            // as Cancelled: the deferred `ResumeRepairs` cancel may not have
            // landed yet, and nothing else would ever answer its `task`
            // tool_use before the provider sees it (HTTP 400).
            is_replay_candidate(t, &session.stuck_task_ids)
                && !answered.contains(t.task_id.as_str())
                && crate::dangling_tools::task_tool_use_visible(t, &session.messages)
        })
        .collect();
    if cancelled.is_empty() {
        return;
    }
    // Abandon (don't replay) the cancelled subagents when the user is moving
    // on to new input. Three signals trigger this:
    //  1. has_new_input — the TUI submits user_text directly (not via the store
    //     queue), so we pass a flag from run_loop instead of querying rows.
    //  2. pending steers — the web layer admits to the store first, then drains;
    //     a steer means the user explicitly redirected mid-subagent.
    //  3. pending queue — a queued prompt is waiting to be claimed.
    // In all three cases the user wants to move on, not silently resume the
    // interrupted child. Backfill a terminal "cancelled" tool_result so the
    // transcript stays well-formed, and mark each task Failed so it is never
    // replayed again.
    let has_pending_steers = store
        .pending_inputs(&session.id, Delivery::Steer)
        .await
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let has_pending_queue = store
        .pending_inputs(&session.id, Delivery::Queue)
        .await
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    if has_new_input || has_pending_steers || has_pending_queue {
        abandon_cancelled_tasks(session, &store, &cancelled).await;
        return;
    }
    let cancel = session.cancel.clone();
    let mut backfill: Vec<ContentBlock> = Vec::with_capacity(cancelled.len());
    for task in &cancelled {
        if let Some(c) = &cancel {
            if c.is_cancelled() {
                break;
            }
        }
        let outcome = replay_child(
            store.clone(),
            task,
            &session.config,
            &session.client,
            &session.working_dir,
            cancel.as_ref(),
        )
        .await;
        let (text, ok) = match outcome {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(
                    task_id = %task.task_id,
                    child = %task.child_session_id,
                    error = %e,
                    "cancelled subagent replay failed; backfilling an error result"
                );
                (format!("subagent resume failed: {e:#}"), false)
            }
        };
        let _ = store
            .complete_subagent_task(&task.parent_session_id, &task.task_id, &text, ok)
            .await;
        backfill.push(ContentBlock::ToolResult {
            tool_use_id: task.task_id.clone(),
            content: text,
            is_error: !ok,
            images: Vec::new(),
        });
    }
    if backfill.is_empty() {
        return;
    }
    let tool_msg = Message {
        provider_state: None,
        display: None,
        id: crate::runner::new_id(),
        role: Role::Tool,
        blocks: backfill,
        model: None,
        agent: None,
        usage: MessageUsage::default(),
        created_at: now_ms(),
        synthetic: false,
    };
    session.record(tool_msg).await;
}

/// Backfill terminal "cancelled" tool_results for subagent tasks that were
/// interrupted by a user steer (redirect), WITHOUT re-running the children.
/// Each task's `tool_use` gets a terminal error `tool_result` so the transcript
/// stays well-formed (no dangling ids that providers reject with HTTP 400), and
/// the task is marked Failed so `replay_cancelled_tasks` never picks it up
/// again. Used when the user steers or submits new input mid-subagent: they
/// want to move on, not resume the interrupted child.
async fn abandon_cancelled_tasks(
    session: &mut SessionState,
    store: &Arc<dyn Store>,
    tasks: &[SubagentTaskRecord],
) {
    const MSG: &str = "cancelled: the user moved on to new input (redirect).";
    let mut backfill: Vec<ContentBlock> = Vec::with_capacity(tasks.len());
    for task in tasks {
        let _ = store
            .complete_subagent_task(&task.parent_session_id, &task.task_id, MSG, false)
            .await;
        backfill.push(ContentBlock::ToolResult {
            tool_use_id: task.task_id.clone(),
            content: MSG.to_string(),
            is_error: true,
            images: Vec::new(),
        });
        tracing::info!(
            task_id = %task.task_id,
            child = %task.child_session_id,
            "abandoning cancelled subagent (user moved on) instead of replaying"
        );
    }
    let tool_msg = Message {
        provider_state: None,
        display: None,
        id: crate::runner::new_id(),
        role: Role::Tool,
        blocks: backfill,
        model: None,
        agent: None,
        usage: MessageUsage::default(),
        created_at: now_ms(),
        synthetic: false,
    };
    session.record(tool_msg).await;
}

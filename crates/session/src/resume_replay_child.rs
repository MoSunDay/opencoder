//! Single-child replay primitive for session recovery, split out of
//! `resume_replay.rs` to keep each file under the 400-line cap.
//! `replay_child` resumes one interrupted child task from its persisted
//! transcript and runs it to completion under a bounded, cancellable
//! deadline; its callers in `resume_replay` backfill the result into the
//! parent transcript.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use opencoder_core::{message::now_ms, Config, Role};
use opencoder_llm::ChatStream;
use opencoder_store::{EventKind, SessionEventRecord, Store, SubagentTaskRecord};

use crate::resume::resume;
use tokio_util::sync::CancellationToken;

/// Resume a single child task and run it to completion with an empty prompt
/// ("continue"). The child's continuation messages and events are persisted to
/// its own session, mirroring `run_subagent`. Returns `(result_text, ok)`.
///
/// Bounded by `config.replay_timeout()` and abortable via `parent_cancel` so
/// recovery can never freeze the parent indefinitely: an interrupted subagent
/// is re-run, but a wedged child (slow-but-alive LLM stream, near-doom loop)
/// is cut off and its partial result backfilled instead.
pub(crate) async fn replay_child(
    store: Arc<dyn Store>,
    task: &SubagentTaskRecord,
    config: &Config,
    client: &Arc<dyn ChatStream>,
    working_dir: &Path,
    parent_cancel: Option<&CancellationToken>,
) -> Result<(String, bool)> {
    // A disabled `subagent` toggle must not start children during recovery.
    if !config.subagent_enabled() {
        return Err(anyhow!("subagent dispatch is disabled (`subagent: false`)"));
    }
    // Children never carry subagent tasks of their own (no `task` tool), so
    // resume()'s stuck-task path is a no-op here; its dangling-`tool_use`
    // reconciliation correctly patches a child interrupted mid-tool-call.
    let mut child = resume(
        store.clone(),
        &task.child_session_id,
        config.clone(),
        client.clone(),
        working_dir.to_path_buf(),
    )
    .await?;

    // resume() leaves `cancel` as `None`; without a token the run loop's
    // interrupt check is skipped entirely, so a parent cancel or the replay
    // timeout could never break the child out of its loop. Install one.
    let child_token = CancellationToken::new();
    child.cancel = Some(child_token.clone());

    // Incremental child-event persistence (same ordered-flusher pattern as
    // `run_subagent`): events reach the DB as they are produced so a second
    // interruption still leaves partial child progress reconstructable.
    let child_id = task.child_session_id.clone();
    let (ev_tx, ev_rx) =
        tokio::sync::mpsc::channel::<SessionEventRecord>(crate::event_sink::CAPACITY);
    let flush_store = Some(store.clone());
    // Batched, lossless drain (shared with TUI/web/subagent surfaces).
    let flusher = tokio::spawn(crate::event_sink::run_flusher(flush_store, ev_rx));
    let mut registry = crate::tools::registry();
    crate::tools::bind_shell_identity(&mut registry, child.harness.run_as.as_ref());

    // Overall replay deadline. Recovery must not block the user indefinitely:
    // the only internal cap on `run_with_registry` is the per-LLM-turn idle
    // timeout, so a child could otherwise run across many turns for hours.
    let run_dur = config.replay_timeout();

    // Boxed to break the run_with_registry -> replay_cancelled_tasks ->
    // replay_child -> run_with_registry recursion (children hold no task tool,
    // so replay_cancelled_tasks is a no-op there, but the type must be finite).
    let run = Box::pin(crate::runner::run_with_registry(
        &mut child,
        String::new(),
        Vec::new(),
        &registry,
        move |cev| {
            let rec = SessionEventRecord {
                session_id: child_id.clone(),
                kind: cev.coarse_kind(),
                payload: serde_json::to_value(&cev).unwrap_or(serde_json::Value::Null),
                ts: now_ms(),
                seq: None,
                sse_kind: Some(cev.sse_kind().to_string()),
            };
            // `try_send` is sync/non-blocking; on a full channel (slow-DB
            // backpressure) delta fragments are silently dropped (display-only
            // — the child's authoritative text lands via its messages append),
            // everything else is logged and dropped.
            match ev_tx.try_send(rec) {
                Ok(()) => {}
                Err(tokio::sync::mpsc::error::TrySendError::Full(rec))
                    if rec.kind == EventKind::TextDelta => {}
                Err(e) => {
                    tracing::warn!(error = %e, "replay: child event channel full/closed, dropping event");
                }
            }
        },
    ));

    // Race the child run against the replay deadline and parent cancellation.
    // Whichever non-run branch wins cancels the child token (graceful stop at
    // the next turn boundary) and the `run` future is dropped (hard cancel of
    // any in-flight LLM/tool call). The authoritative child text is already
    // persisted via `session.record()`, so partial completion is recoverable.
    let res = tokio::select! {
        biased;
        _ = async {
            match parent_cancel {
                Some(t) => t.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        } => {
            child_token.cancel();
            tracing::info!(
                task_id = %task.task_id,
                child = %task.child_session_id,
                "replay cancelled by parent during recovery"
            );
            Err(anyhow!("replay cancelled"))
        }
        _ = tokio::time::sleep(run_dur) => {
            child_token.cancel();
            tracing::warn!(
                task_id = %task.task_id,
                child = %task.child_session_id,
                timeout_secs = run_dur.as_secs(),
                "replay timed out during recovery; backfilling partial result"
            );
            Err(anyhow!("replay timed out after {}s", run_dur.as_secs()))
        }
        r = run => r,
    };

    // The callback owned `ev_tx`; once `run_with_registry` returns (or is
    // cancelled) the closure is dropped, closing the channel so the flusher
    // drains and exits. Bound the wait so a wedged DB flusher cannot freeze
    // recovery; the authoritative child text is already persisted.
    let _ = tokio::time::timeout(Duration::from_secs(30), flusher).await;

    let ok = res.is_ok();
    let text = child
        .messages
        .iter()
        .rev()
        .find(|m| m.role == Role::Assistant)
        .map(|m| m.text())
        .unwrap_or_default();
    Ok((text, ok))
}

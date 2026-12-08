//! Subagent card reconstruction for transcript replays.
//!
//! Extracted from `replay.rs`: a replay of a session with N subagent children
//! rebuilds N child `ChatView`s, each from its own persisted event log. The
//! per-card builder ([`build_subagent_block`]) is infallible and read-only, so
//! [`build_subagent_blocks`] runs the cards concurrently (behind a small
//! semaphore) while returning them in the caller's order — the transcript
//! shape and the token accounting stay byte-identical to a serial rebuild.

use std::sync::Arc;

use opencoder_session::SessionEvent;
use opencoder_store::{Store, SubagentStatus, SubagentTaskRecord};
use serde::Deserialize;

use crate::chat::{short, subagent_summary_preview, ChatBlock, ChatView};
use crate::terminal_text::sanitize_single_line;

/// Upper bound on child event logs read in parallel. The store's read pool is
/// small, so a wider bound only moves the queue; 8 keeps a large session's
/// cards from serialising without flooding the pool.
pub(super) const CARD_CONCURRENCY: usize = 8;

/// Push a reconstructed subagent block, folding the child's lifetime token
/// spend into the parent's `[tok cost]` — mirrors the live path where
/// `SubagentChild(LlmUsage)` events accumulate into the parent view.
pub(super) fn push_subagent_block(chat: &mut ChatView, block: ChatBlock) {
    if let ChatBlock::Subagent { view, .. } = &block {
        chat.tokens_total = chat.tokens_total.saturating_add(view.tokens_total);
    }
    chat.blocks.push(block);
}

/// Build every subagent card of one replay in a single concurrent batch and
/// return the blocks in the exact order `order` lists the records.
///
/// `order` is the transcript's consumption order (the caller generated it from
/// the same partition it pushes from), so the caller simply pushes the
/// returned blocks in sequence. A card whose task panicked is rebuilt inline
/// on the caller's task instead of being dropped: the transcript keeps its
/// shape and the token fold stays complete.
pub(super) async fn build_subagent_blocks(
    order: Vec<SubagentTaskRecord>,
    store: &Arc<dyn Store>,
) -> Vec<ChatBlock> {
    let total = order.len();
    if total < 2 {
        // A single card has nothing to overlap with; building it inline keeps
        // the common one-child session off the scheduler entirely.
        let mut blocks = Vec::with_capacity(total);
        for task in &order {
            blocks.push(build_subagent_block(task, store).await);
        }
        return blocks;
    }
    let semaphore = Arc::new(tokio::sync::Semaphore::new(CARD_CONCURRENCY));
    let mut set = tokio::task::JoinSet::new();
    for (idx, task) in order.iter().cloned().enumerate() {
        // A closed semaphore is a programming error (never dropped here).
        let permit = semaphore
            .clone()
            .acquire_owned()
            .await
            .expect("subagent card semaphore closed");
        let store = store.clone();
        set.spawn(async move {
            let block = build_subagent_block(&task, &store).await;
            drop(permit);
            (idx, block)
        });
    }
    let mut slots: Vec<Option<ChatBlock>> = vec![None; total];
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((idx, block)) => slots[idx] = Some(block),
            Err(error) => tracing::warn!(error = %error, "subagent card rebuild task panicked"),
        }
    }
    let mut blocks = Vec::with_capacity(total);
    for (slot, task) in slots.into_iter().zip(&order) {
        blocks.push(match slot {
            Some(block) => block,
            None => build_subagent_block(task, store).await,
        });
    }
    blocks
}

/// Reconstruct a `ChatBlock::Subagent` from a persisted `SubagentTaskRecord`,
/// including rebuilding the child `ChatView` from stored events.
pub(super) async fn build_subagent_block(
    task: &SubagentTaskRecord,
    store: &Arc<dyn Store>,
) -> ChatBlock {
    let (done, ok, cancelled, summary) = match task.status {
        SubagentStatus::Completed => (
            true,
            task.ok.unwrap_or(true),
            false,
            task.result.clone().unwrap_or_default(),
        ),
        SubagentStatus::Failed => (true, false, false, task.result.clone().unwrap_or_default()),
        SubagentStatus::Cancelled => (true, false, true, "(cancelled)".to_string()),
        SubagentStatus::Running | SubagentStatus::Unknown => {
            // Interrupted during resume — display as done/failed with a marker.
            (true, false, false, "(interrupted)".to_string())
        }
    };

    let mut view = reconstruct_child_view(&task.child_session_id, &task.agent, store).await;
    // The persisted event log may end mid-stream (crash / kill between
    // flushes): the child never emitted its round-terminal frames, and
    // unlike the live path — whose `mark_subagent_done` finalizes the child
    // view — a rebuilt view has no turn end to repair it. Finalize once
    // here so a truncated log never resurrects an open Say whose body
    // renders raw markdown.
    view.finalize_assistant();

    ChatBlock::Subagent {
        id: task.task_id.clone(),
        child_session_id: task.child_session_id.clone(),
        kind: sanitize_single_line(&task.agent).into_owned(),
        prompt: short(&task.prompt, 90),
        view,
        done,
        ok,
        cancelled,
        // The persisted `result` is the FULL text (multi-line, kilobytes):
        // bound it to the same single row the live card shows.
        summary: subagent_summary_preview(&summary),
        started_at_ms: task.started_at,
        elapsed_ms: task
            .completed_at
            .map(|c| ((c - task.started_at).max(0)) as u64),
    }
}

/// Rebuild a child `ChatView` from persisted events (primary) or messages
/// (fallback) under the child session id.
pub(super) async fn reconstruct_child_view(
    child_session_id: &str,
    agent_name: &str,
    store: &Arc<dyn Store>,
) -> ChatView {
    // Primary: replay persisted events.
    let events = store
        .events_after(child_session_id, 0)
        .await
        .unwrap_or_default();
    if !events.is_empty() {
        let mut view = ChatView {
            agent: sanitize_single_line(agent_name).into_owned(),
            ..Default::default()
        };
        for rec in &events {
            if let Some(ev) = deserialize_event(&rec.payload) {
                view.apply(&ev);
            }
        }
        // `apply` already accumulates the ctx estimate on discrete events
        // (tool start/end, queue/steer consumed, compaction, ...), so the
        // meter comes for free. Deliberately NO second full `load_messages`
        // scan per child: it doubled the query cost of every transcript
        // rebuild, and only the crash-lost tail of the event log could ever
        // be missed — a minor under-report, not a correctness bug.
        return view;
    }

    // Fallback: replay messages.
    tracing::debug!(
        child_session_id,
        "no persisted events for subagent child, falling back to messages"
    );
    let messages = store
        .load_messages(child_session_id)
        .await
        .unwrap_or_default();
    if messages.is_empty() {
        tracing::debug!(
            child_session_id,
            "no events or messages for subagent child session"
        );
    }
    super::replay::replay_messages(agent_name, &messages)
}

/// Deserialize a `SessionEvent` from a stored event payload.
/// Child events are double-encoded: `Value::String(json_string)`.
pub(super) fn deserialize_event(payload: &serde_json::Value) -> Option<SessionEvent> {
    match payload {
        serde_json::Value::String(s) => serde_json::from_str::<SessionEvent>(s)
            .map_err(|e| tracing::warn!(error = %e, "failed to deserialize string event payload"))
            .ok(),
        // Borrow the value: `Deserialize for &Value` walks it in place, so a
        // large child frame is parsed once instead of clone + re-parse.
        other => SessionEvent::deserialize(other)
            .map_err(|e| tracing::warn!(error = %e, "failed to deserialize json event payload"))
            .ok(),
    }
}

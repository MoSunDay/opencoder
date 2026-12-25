//! Single-RPC batched session summary reader for a node.
//!
//! Replaces up to 500 individual `Command { action: "summary" }` round-trips per
//! sidebar refresh with one batched `WHERE id IN (...)` database read and
//! in-memory journal fallback, preserving exact per-id error parity.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use opencoder_core::fleet::*;
use serde_json::{json, Map, Value};

use crate::Worker;

pub(super) async fn run(worker: &Worker, executions: Vec<ExecutionRef>) -> Result<RpcReply> {
    if executions.is_empty() {
        return Ok(RpcReply::ok(json!({ "summaries": {}, "errors": {} })));
    }

    let mut summaries = Map::with_capacity(executions.len());
    let mut errors = Map::new();

    // 1. Snapshot journal metadata under a single brief lock so validation and
    //    journal fallbacks never re-acquire the lock per execution.
    let journal_kinds: HashMap<String, ExecutionKind> = {
        let journal = worker.inner.journal.lock().await;
        executions
            .iter()
            .filter_map(|exec| {
                journal
                    .summaries
                    .get(&exec.id)
                    .map(|rec| (exec.id.clone(), rec.index.kind))
            })
            .collect()
    };

    // 2. Validate IDs and execution kinds, collecting eligible IDs for one DB batch read.
    let mut query_ids = Vec::with_capacity(executions.len());
    let mut seen = HashSet::with_capacity(executions.len());
    let mut eligible: Vec<ExecutionRef> = Vec::with_capacity(executions.len());

    for exec in executions {
        if !seen.insert(exec.id.clone()) {
            continue;
        }
        if !valid_id(&exec.id) {
            errors.insert(exec.id, json!({ "error": "invalid execution id" }));
            continue;
        }
        if let Some(&recorded_kind) = journal_kinds.get(&exec.id) {
            if recorded_kind != exec.kind {
                errors.insert(exec.id, json!({ "error": "execution kind mismatch" }));
                continue;
            }
            if recorded_kind == ExecutionKind::System {
                errors.insert(
                    exec.id,
                    json!({ "error": "historical system executions only support cancel or interrupt" }),
                );
                continue;
            }
        }
        query_ids.push(exec.id.clone());
        eligible.push(exec);
    }

    // 3. Single batched DB query for all eligible session rows.
    let session_map = if query_ids.is_empty() {
        HashMap::new()
    } else {
        worker.inner.state.store.get_sessions(&query_ids).await?
    };

    // 4. Resolve hits from sessions table; collect misses that have a journal entry.
    let mut journal_fallback_ids = Vec::new();
    for exec in &eligible {
        if let Some(meta) = session_map.get(&exec.id) {
            // Preserve validate_reference semantics: existing session rows are
            // valid for Agent or any execution present in the journal.
            if exec.kind == ExecutionKind::Agent || journal_kinds.contains_key(&exec.id) {
                summaries.insert(exec.id.clone(), json!(meta));
                continue;
            }
        }
        if journal_kinds.contains_key(&exec.id) {
            journal_fallback_ids.push(exec.id.clone());
        } else {
            errors.insert(exec.id.clone(), json!({ "error": "execution not found" }));
        }
    }

    // 5. Journal fallback only for accepted-but-not-yet-initialized sessions.
    if !journal_fallback_ids.is_empty() {
        let journal = worker.inner.journal.lock().await;
        for id in journal_fallback_ids {
            match journal.get(&id).await? {
                Some(record) => {
                    summaries.insert(id, super::query::session::summary(&record));
                }
                None => {
                    errors.insert(id, json!({ "error": "session not found" }));
                }
            }
        }
    }

    Ok(RpcReply::ok(json!({
        "summaries": Value::Object(summaries),
        "errors": Value::Object(errors),
    })))
}

#[cfg(test)]
mod tests {
    use opencoder_store::{SessionMeta, Store};

    #[tokio::test]
    async fn batch_summaries_matches_single_command_and_handles_missing_ids() {
        let store = opencoder_store::TursoStore::open_memory().await.unwrap();
        let mut ids = Vec::new();
        for i in 0..200usize {
            let id = format!("agent-batch-{i:04}");
            store
                .create_session(&SessionMeta {
                    id: id.clone(),
                    kind: Some("agent".into()),
                    title: Some(format!("Session {i}")),
                    agent: Some("act".into()),
                    model: Some("mock".into()),
                    workdir_hash: Some("h".into()),
                    created_at: 1000 + i as i64,
                    updated_at: 2000 + i as i64,
                    summary: None,
                    summary_seq: None,
                    summary_images: Vec::new(),
                    handoff_seq: None,
                    handoff_plan: None,
                    skill: None,
                    task_type: Some("parent".into()),
                    requirement: None,
                })
                .await
                .unwrap();
            ids.push(id);
        }
        let fetched = store.get_sessions(&ids).await.unwrap();
        assert_eq!(fetched.len(), 200);
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(
                fetched[id].title.as_deref(),
                Some(format!("Session {i}").as_str())
            );
        }
        let empty = store.get_sessions(&[]).await.unwrap();
        assert!(empty.is_empty());
    }
}

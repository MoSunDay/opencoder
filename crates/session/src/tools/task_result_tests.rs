//! Tests for the `task_result` readback: window semantics shared with `read`
//! (pagination, footer, token budget) and the session-scoped rejections
//! (unknown id, cross-session, running, no store). The store is a real
//! in-memory TursoStore — the readback contract IS the store contract.

use super::run as task_result_run;
use crate::runner::new_id;
use opencoder_store::{SessionMeta, Store, SubagentStatus, SubagentTaskRecord, TursoStore};
use serde_json::json;
use std::sync::Arc;

fn meta(id: &str) -> SessionMeta {
    SessionMeta {
        kind: None,
        id: id.into(),
        title: Some(id.into()),
        agent: Some("build".into()),
        model: Some("m".into()),
        workdir_hash: None,
        created_at: 0,
        updated_at: 0,
        summary: None,
        summary_seq: None,
        summary_images: vec![],
        handoff_seq: None,
        handoff_plan: None,
        skill: None,
        task_type: Some(opencoder_store::TASK_TYPE_SUBAGENT.to_string()),
        requirement: None,
    }
}

fn rec(task_id: &str, parent: &str, child: &str) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: task_id.into(),
        name: Some("calm-heron".into()),
        parent_session_id: parent.into(),
        child_session_id: child.into(),
        parent_message_id: None,
        agent: "explore".into(),
        prompt: "p".into(),
        result: None,
        status: SubagentStatus::Running,
        ok: None,
        started_at: 0,
        completed_at: None,
    }
}

async fn seeded() -> Arc<dyn Store> {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store.create_session(&meta("parent-1")).await.unwrap();
    store.create_session(&meta("child-1")).await.unwrap();
    store.create_session(&meta("parent-2")).await.unwrap();
    store.create_session(&meta("child-2")).await.unwrap();
    // Results land through `complete_subagent_task` (the INSERT row starts
    // running with a NULL result — the production write path).
    let full = (1..=500)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    store
        .create_subagent_task(&rec("t1", "parent-1", "child-1"))
        .await
        .unwrap();
    store
        .complete_subagent_task("parent-1", "t1", &full, true)
        .await
        .unwrap();
    // A running task with no result.
    store
        .create_subagent_task(&rec("t-run", "parent-1", "child-1"))
        .await
        .unwrap();
    // A failed task: the failure text is returned as-is.
    store
        .create_subagent_task(&rec("t-fail", "parent-1", "child-1"))
        .await
        .unwrap();
    store
        .complete_subagent_task("parent-1", "t-fail", "subagent failed: stream ended", false)
        .await
        .unwrap();
    // The SAME task id under ANOTHER parent: a different row with a
    // different result. Each parent must read its own copy.
    store
        .create_subagent_task(&rec("t1", "parent-2", "child-2"))
        .await
        .unwrap();
    store
        .complete_subagent_task("parent-2", "t1", "other session's copy", true)
        .await
        .unwrap();
    // Tasks that exist ONLY under parent-2: one completed, one still Running
    // with no result (so a "still running" answer would leak its existence).
    store
        .create_subagent_task(&rec("t-foreign", "parent-2", "child-2"))
        .await
        .unwrap();
    store
        .complete_subagent_task("parent-2", "t-foreign", "foreign only", true)
        .await
        .unwrap();
    store
        .create_subagent_task(&rec("t-foreign-run", "parent-2", "child-2"))
        .await
        .unwrap();
    store
}

async fn run_tool(store: Option<&Arc<dyn Store>>, input: serde_json::Value) -> String {
    task_result_run(store, "parent-1", &input).await.content
}

#[tokio::test]
async fn pages_with_read_window_semantics() {
    let store = seeded().await;
    let out = run_tool(Some(&store), json!({ "task_id": "t1" })).await;
    // Header names the alias, agent, status and the total line count.
    assert!(
        out.starts_with("# subagent \"calm-heron\" [explore] — completed, 500 lines"),
        "{out}"
    );
    // Default 200 lines, numbered like read.
    assert!(out.contains("    1: line 1"));
    assert!(out.contains("  200: line 200"));
    assert!(!out.contains("  201:"));
    assert!(out.contains("total_lines: 500"));
    assert!(out.contains("lines_read: 200"));
    assert!(
        !out.contains("[INCOMPLETE READ]"),
        "a line-limit stop is not a token cap"
    );
}

#[tokio::test]
async fn offset_and_limit_slice_like_read() {
    let store = seeded().await;
    let out = run_tool(
        Some(&store),
        json!({ "task_id": "t1", "offset": 480, "limit": 1000 }),
    )
    .await;
    assert!(out.contains("  480: line 480"));
    assert!(out.contains("  500: line 500"));
    assert!(out.contains("offset: 480"));
}

#[tokio::test]
async fn token_budget_truncates_with_resume_footer() {
    // Own store: the shared fixture's 500 short lines stay under the token
    // budget (a line-limit stop), so this test seeds wide lines (~50 tokens
    // each) so 1000 of them blow past MAX_TOKENS mid-window.
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store.create_session(&meta("parent-1")).await.unwrap();
    store.create_session(&meta("child-1")).await.unwrap();
    store
        .create_subagent_task(&rec("t-wide", "parent-1", "child-1"))
        .await
        .unwrap();
    let wide = (1..=1000)
        .map(|i| format!("line {i} {}", "x".repeat(180)))
        .collect::<Vec<_>>()
        .join("\n");
    store
        .complete_subagent_task("parent-1", "t-wide", &wide, true)
        .await
        .unwrap();
    let out = task_result_run(
        Some(&store),
        "parent-1",
        &json!({ "task_id": "t-wide", "limit": 1000 }),
    )
    .await
    .content;
    assert!(
        out.contains("[INCOMPLETE READ] output truncated at token limit; re-read with offset="),
        "{out}"
    );
}

#[tokio::test]
async fn unknown_task_id_reads_as_missing() {
    let store = seeded().await;
    let out = run_tool(Some(&store), json!({ "task_id": "nope" })).await;
    assert_eq!(out, "no subagent task nope in this session");
}

/// The readback is scoped to the session the runner passes: the identity
/// is `(parent_session_id, task_id)`, so a task id another session reused
/// resolves to THIS session's row, and a task that exists only under
/// another session reads as missing -- never as "still running" either.
#[tokio::test]
async fn task_result_scopes_readback_to_parent_session() {
    let store = seeded().await;
    // Same id, two parents: each reads its own row.
    let mine = task_result_run(Some(&store), "parent-1", &json!({ "task_id": "t1" }))
        .await
        .content;
    assert!(mine.contains("    1: line 1"), "{mine}");
    assert!(mine.contains("total_lines: 500"), "{mine}");
    assert!(!mine.contains("other session's copy"), "{mine}");
    let theirs = task_result_run(Some(&store), "parent-2", &json!({ "task_id": "t1" }))
        .await
        .content;
    assert!(theirs.contains("    1: other session's copy"), "{theirs}");
    assert!(!theirs.contains("    1: line 1"), "{theirs}");
    // A task that exists only under parent-2 is missing for parent-1...
    for foreign in ["t-foreign", "t-foreign-run"] {
        let out = task_result_run(Some(&store), "parent-1", &json!({ "task_id": foreign }))
            .await
            .content;
        assert_eq!(
            out,
            format!("no subagent task {foreign} in this session"),
            "a foreign task must read as missing, not expose status or result"
        );
    }
    // ...and readable only through its own parent.
    let own = task_result_run(Some(&store), "parent-2", &json!({ "task_id": "t-foreign" }))
        .await
        .content;
    assert!(own.contains("    1: foreign only"), "{own}");
}

#[tokio::test]
async fn limit_below_one_is_a_model_visible_error() {
    let store = seeded().await;
    for bad in [0, -1] {
        let out = run_tool(Some(&store), json!({ "task_id": "t1", "limit": bad })).await;
        assert_eq!(out, "task_result: limit must be at least 1");
    }
    // The smallest meaningful limit still pages.
    let out = run_tool(Some(&store), json!({ "task_id": "t1", "limit": 1 })).await;
    assert!(out.contains("    1: line 1"), "{out}");
    assert!(out.contains("lines_read: 1"), "{out}");
    assert!(!out.contains("    2: line 2"), "{out}");
}

#[tokio::test]
async fn running_task_refuses_polling() {
    let store = seeded().await;
    let out = run_tool(Some(&store), json!({ "task_id": "t-run" })).await;
    assert_eq!(
        out,
        "still running; delivered when it finishes — do not poll"
    );
}

#[tokio::test]
async fn failed_result_is_returned_and_labelled() {
    let store = seeded().await;
    let out = run_tool(Some(&store), json!({ "task_id": "t-fail" })).await;
    assert!(
        out.starts_with("# subagent \"calm-heron\" [explore] — failed, 1 lines"),
        "{out}"
    );
    assert!(out.contains("subagent failed: stream ended"));
}

#[tokio::test]
async fn no_store_names_the_limit() {
    let out = run_tool(None, json!({ "task_id": "t1" })).await;
    assert_eq!(out, "results are not persisted in this session");
}

#[tokio::test]
async fn missing_task_id_is_a_model_visible_error() {
    let store = seeded().await;
    let out = run_tool(Some(&store), json!({})).await;
    assert_eq!(out, "task_result requires a task_id");
    let _ = new_id();
}

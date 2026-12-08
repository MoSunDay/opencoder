//! Tests for `prepare_launch`: the launch-time alias dedupes against the
//! names already stored for the SAME parent session (read through the
//! metadata-only store list), and `parent_readback` follows the parent's
//! tool allow list so a truncated result never points at a tool the parent
//! does not have. The store is a real in-memory TursoStore -- the dedup
//! contract IS the store's per-parent task list.

use std::collections::HashSet;
use std::sync::Arc;

use opencoder_core::{resolve_agent, Config};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_store::{SessionMeta, Store, SubagentStatus, SubagentTaskRecord, TursoStore};
use serde_json::json;

use super::prepare_launch;
use crate::runner::subagent_name::for_task;
use crate::SessionState;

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

/// A completed task row that only matters for its `name` (the alias already
/// taken); the result text is irrelevant to the dedup.
fn named_task(task_id: &str, parent: &str, name: &str) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: task_id.into(),
        name: Some(name.into()),
        parent_session_id: parent.into(),
        child_session_id: "child-1".into(),
        parent_message_id: None,
        agent: "explore".into(),
        prompt: "p".into(),
        result: Some("done".into()),
        status: SubagentStatus::Completed,
        ok: Some(true),
        started_at: 0,
        completed_at: Some(1),
    }
}

fn session(id: &str, agent: &str, store: Option<Arc<dyn Store>>) -> SessionState {
    let session = SessionState::new(
        id,
        resolve_agent(agent).expect("agent must resolve"),
        Config::default(),
        Arc::new(MockChatClient::new()) as Arc<dyn ChatStream>,
        std::env::temp_dir().join("opencoder-launch-tests"),
    );
    match store {
        Some(store) => session.with_store(store),
        None => session,
    }
}

async fn seeded() -> Arc<dyn Store> {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    for id in ["parent-1", "parent-2", "child-1"] {
        store.create_session(&meta(id)).await.unwrap();
    }
    store
}

#[tokio::test]
async fn launch_alias_dedupes_against_the_parents_stored_tasks() {
    let store = seeded().await;
    let base = for_task("call-x", &HashSet::new());
    // Another parent already took the base alias: dedup is per parent, so
    // parent-1's first launch still gets it.
    store
        .create_subagent_task(&named_task("call-old", "parent-2", &base))
        .await
        .unwrap();
    let launch = prepare_launch(
        json!({ "prompt": "p" }),
        "call-x",
        &session("parent-1", "act", Some(store.clone())),
    )
    .await
    .expect("a valid launch must be prepared");
    assert_eq!(launch.name.as_deref(), Some(base.as_str()));
    assert_eq!(launch.parent_id, "parent-1");

    // Once parent-1 itself has recorded the base alias, the same call id
    // dedupes to the numbered variant -- read back from the store, not from
    // in-memory state (the session above was freshly built).
    store
        .create_subagent_task(&named_task("call-old", "parent-1", &base))
        .await
        .unwrap();
    let launch = prepare_launch(
        json!({ "prompt": "p" }),
        "call-x",
        &session("parent-1", "act", Some(store)),
    )
    .await
    .expect("a valid launch must be prepared");
    assert_eq!(launch.name, Some(format!("{base}-2")));
}

#[tokio::test]
async fn launch_without_a_store_is_unnamed() {
    let launch = prepare_launch(
        json!({ "prompt": "p" }),
        "call-x",
        &session("p", "act", None),
    )
    .await
    .expect("a valid launch must be prepared");
    assert_eq!(
        launch.name, None,
        "nothing is persisted, so nothing is named"
    );
    assert!(launch.store.is_none());
}

/// The truncation pointer may only name `task_result` when the parent holds
/// that tool: task-capable parents (act / plan / command) allow the readback,
/// a subagent-type parent (build / explore) does not.
#[tokio::test]
async fn parent_readback_follows_the_parents_tool_allow_list() {
    for (agent, expected) in [
        ("act", true),
        ("plan", true),
        ("build", false),
        ("explore", false),
    ] {
        let launch = prepare_launch(
            json!({ "prompt": "p" }),
            "call-x",
            &session("p", agent, None),
        )
        .await
        .expect("a valid launch must be prepared");
        assert_eq!(
            launch.parent_readback, expected,
            "agent {agent} readback capability must follow its allow list"
        );
    }
}

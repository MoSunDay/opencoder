//! `resume_deferred` / `ResumeRepairs`: the two durable resume repairs —
//! cancelling a subagent task left `Running` by a dead process, and persisting
//! the synthesized error `tool_result` for a dangling `tool_use` — are handed
//! back to the caller instead of being written inline (`resume` applies the
//! same `ResumeRepairs` itself before returning). The in-memory transcript is
//! already repaired either way; only the durable echo is deferred. Both
//! repairs are idempotent: once applied, the next resume re-derives nothing
//! (empty repair set), so a missed apply is retried and an applied one is not
//! duplicated.

use std::path::PathBuf;
use std::sync::Arc;

use opencoder_core::{ContentBlock, Message, Role};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_session::dangling_tools::DANGLING_RESULT_MSG;
use opencoder_session::{resume, resume_deferred, ResumeRepairs, SessionState};
use opencoder_store::{Store, SubagentStatus, SubagentTaskRecord};

mod common;
use common::*;

const PARENT: &str = "parent";
const CHILD: &str = "child";
const CLEAN: &str = "clean";
const TASK_ID: &str = "task-stuck";
const BASH_USE_ID: &str = "bash-1";

/// A subagent task row for `PARENT` / `CHILD` in the given lifecycle state.
fn task_row(task_id: &str, status: SubagentStatus) -> SubagentTaskRecord {
        SubagentTaskRecord {
        task_id: task_id.into(),
        name: None,
        parent_session_id: PARENT.into(),
        child_session_id: CHILD.into(),
        parent_message_id: Some("a1".into()),
        agent: "explore".into(),
        prompt: "explore the codebase".into(),
        result: None,
        status,
        ok: None,
        started_at: 0,
        completed_at: None,
    }
}

/// An assistant turn carrying one non-`task` tool_use: no subagent record can
/// make it replayable, so after an interrupt it is a plain dangling call that
/// resume must answer with a synthetic error result.
fn plain_tool_turn(msg_id: &str, tool_use_id: &str) -> Message {
    let mut msg = Message::assistant(msg_id);
    msg.blocks.push(ContentBlock::ToolUse {
        id: tool_use_id.into(),
        name: "bash".into(),
        input: serde_json::json!({"command": "ls"}),
    });
    msg
}

/// Seed a parent session interrupted mid-run: one `task` dispatch whose task
/// row is still `Running`, plus a second, unanswered non-`task` tool_use.
/// Returns the persisted message count.
async fn seed_interrupted_parent(store: &Arc<dyn Store>) -> usize {
    store
        .create_session(&session_meta(PARENT, "act"))
        .await
        .unwrap();
    store
        .create_session(&session_meta(CHILD, "explore"))
        .await
        .unwrap();
    store
        .append_message(PARENT, &Message::user("u1", "please explore"))
        .await
        .unwrap();
    store
        .append_message(PARENT, &parent_task_turn(&[TASK_ID]))
        .await
        .unwrap();
    store
        .append_message(PARENT, &plain_tool_turn("a2", BASH_USE_ID))
        .await
        .unwrap();
    store
        .create_subagent_task(&task_row(TASK_ID, SubagentStatus::Running))
        .await
        .unwrap();
    store.load_messages(PARENT).await.unwrap().len()
}

async fn task_status(store: &Arc<dyn Store>, task_id: &str) -> SubagentStatus {
    store
        .get_subagent_task(task_id)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("precondition: task row {task_id} must exist"))
        .status
}

/// Assert `blocks` is exactly one error `tool_result` answering `tool_use_id`
/// with the canonical interrupted text.
fn assert_single_error_result(blocks: &[ContentBlock], tool_use_id: &str) {
    assert_eq!(
        blocks.len(),
        1,
        "synthetic message must carry exactly one tool_result, got {blocks:?}"
    );
    match &blocks[0] {
        ContentBlock::ToolResult {
            tool_use_id: id,
            content,
            is_error,
            ..
        } => {
            assert_eq!(
                id, tool_use_id,
                "tool_result must answer the dangling tool_use"
            );
            assert!(*is_error, "synthesized tool_result must be an error result");
            assert_eq!(
                content, DANGLING_RESULT_MSG,
                "synthesized tool_result must carry the interrupted text"
            );
        }
        other => panic!("expected a tool_result for {tool_use_id}, got {other:?}"),
    }
}

/// `resume_deferred` on `id` with the shared mock (unwraps the result).
async fn deferred(
    store: &Arc<dyn Store>,
    id: &str,
    mock: &Arc<MockChatClient>,
) -> (SessionState, ResumeRepairs) {
    resume_deferred(
        store.clone(),
        id,
        config("m"),
        mock.clone() as Arc<dyn ChatStream>,
        PathBuf::from("/tmp"),
    )
    .await
    .unwrap()
}

/// The inline form: `resume` on `PARENT` with the shared mock (unwraps).
async fn inline_resume(store: &Arc<dyn Store>, mock: &Arc<MockChatClient>) -> SessionState {
    resume(
        store.clone(),
        PARENT,
        config("m"),
        mock.clone() as Arc<dyn ChatStream>,
        PathBuf::from("/tmp"),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn resume_deferred_hands_back_repairs_without_writing_them() {
    let store = mem_store().await;
    let n_before = seed_interrupted_parent(&store).await;
    let mock = Arc::new(MockChatClient::new());

    let (session, repairs) = deferred(&store, PARENT, &mock).await;

    // (1) The in-memory transcript is already repaired — the same view
    //     `resume` produces: one synthetic Tool message answering the dangling
    //     `bash` call. The Running task's `task` tool_use stays open on
    //     purpose (it is replayable), so it is NOT answered.
    assert_eq!(
        session.messages.len(),
        n_before + 1,
        "in-memory transcript must already hold the synthesized tool_result"
    );
    let synthesized = session.messages.last().expect("transcript non-empty");
    assert_eq!(
        synthesized.role,
        Role::Tool,
        "synthetic message has the Tool role"
    );
    assert!(
        synthesized.synthetic,
        "synthetic message is flagged synthetic"
    );
    assert_single_error_result(&synthesized.blocks, BASH_USE_ID);
    assert_eq!(
        dangling_tool_uses(&session.messages),
        vec![TASK_ID.to_string()],
        "only the replayable `task` tool_use may remain open in memory"
    );

    // (2) The returned repairs describe exactly the two deferred writes.
    assert_eq!(
        repairs.cancel_task_ids,
        vec![TASK_ID.to_string()],
        "the Running task must be the one cancellation repair"
    );
    let dangling = repairs
        .dangling_results
        .as_ref()
        .expect("the dangling tool_use must yield a synthetic result to persist");
    assert_eq!(
        dangling.id, synthesized.id,
        "the deferred durable echo must be the in-memory synthesized message"
    );
    assert_single_error_result(&dangling.blocks, BASH_USE_ID);

    // (3) Nothing durable yet: `resume_deferred` performs no repair writes.
    assert_eq!(
        task_status(&store, TASK_ID).await,
        SubagentStatus::Running,
        "the task row must still be Running before `apply`"
    );
    let persisted = store.load_messages(PARENT).await.unwrap();
    assert_eq!(
        persisted.len(),
        n_before,
        "no message may be persisted before `apply`: {persisted:?}"
    );
    let mut still_open = dangling_tool_uses(&persisted);
    still_open.sort();
    assert_eq!(
        still_open,
        vec![BASH_USE_ID.to_string(), TASK_ID.to_string()],
        "both tool_uses must still be unanswered in the store before `apply`"
    );
    assert_eq!(mock.call_count(), 0, "resume never calls the LLM");

    // (4) `apply` performs both writes.
    repairs.apply(store.clone(), PARENT).await;
    assert_eq!(
        task_status(&store, TASK_ID).await,
        SubagentStatus::Cancelled,
        "`apply` must mark the stuck task Cancelled"
    );
    let persisted = store.load_messages(PARENT).await.unwrap();
    assert_eq!(
        persisted.len(),
        n_before + 1,
        "`apply` must persist exactly one synthetic message"
    );
    let last = persisted.last().expect("persisted transcript non-empty");
    assert_eq!(
        last.id, synthesized.id,
        "the persisted echo is the in-memory one"
    );
    assert_eq!(
        last.role,
        Role::Tool,
        "persisted synthetic message has the Tool role"
    );
    assert_single_error_result(&last.blocks, BASH_USE_ID);

    // (5) Idempotent re-derivation: task no longer Running, `bash` answered.
    let (_, again) = deferred(&store, PARENT, &mock).await;
    assert!(
        again.is_empty(),
        "a second resume must re-derive no repairs, got {again:?}"
    );
    let _ = inline_resume(&store, &mock).await;
    assert_eq!(
        store.load_messages(PARENT).await.unwrap().len(),
        n_before + 1,
        "a later `resume` must not persist a second synthetic message"
    );
}

#[tokio::test]
async fn resume_writes_repairs_inline_so_later_resume_deferred_is_empty() {
    let store = mem_store().await;
    let n_before = seed_interrupted_parent(&store).await;
    let mock = Arc::new(MockChatClient::new());

    // Contrast: `resume` applies the same repairs before returning.
    inline_resume(&store, &mock).await;
    assert_eq!(
        task_status(&store, TASK_ID).await,
        SubagentStatus::Cancelled,
        "`resume` must write the cancellation inline"
    );
    let persisted = store.load_messages(PARENT).await.unwrap();
    assert_eq!(
        persisted.len(),
        n_before + 1,
        "`resume` must write the synthetic result inline"
    );
    assert_single_error_result(&persisted.last().expect("non-empty").blocks, BASH_USE_ID);

    // Both repairs already durable → nothing left to hand back.
    let (session, repairs) = deferred(&store, PARENT, &mock).await;
    assert!(
        repairs.is_empty(),
        "repairs already applied by `resume` must not be re-derived: {repairs:?}"
    );
    assert_eq!(
        session.messages.len(),
        n_before + 1,
        "in-memory transcript equals the persisted one (no second synthesized message)"
    );
}

#[tokio::test]
async fn resume_deferred_on_clean_session_returns_empty_repairs() {
    let store = mem_store().await;
    store
        .create_session(&session_meta(CLEAN, "act"))
        .await
        .unwrap();
    store
        .append_messages(
            CLEAN,
            &[Message::user("u1", "hello"), Message::assistant("a1")],
        )
        .await
        .unwrap();
    let mock = Arc::new(MockChatClient::new());

    let (session, repairs) = deferred(&store, CLEAN, &mock).await;

    assert!(
        repairs.is_empty(),
        "a clean session needs no repairs: {repairs:?}"
    );
    assert!(repairs.cancel_task_ids.is_empty(), "no tasks to cancel");
    assert!(
        repairs.dangling_results.is_none(),
        "no dangling tool_use to answer"
    );
    assert_eq!(
        session.messages.len(),
        2,
        "clean transcript is loaded unchanged"
    );

    // Applying an empty repair set is a no-op on the store.
    repairs.apply(store.clone(), CLEAN).await;
    assert_eq!(
        store.load_messages(CLEAN).await.unwrap().len(),
        2,
        "empty repairs must not write anything"
    );
}

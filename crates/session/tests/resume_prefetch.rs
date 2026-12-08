//! `resume_with_prefetch` / `ResumePrefetch`: a caller that already read the
//! session row, the harness runtime and the subagent task rows (the TUI
//! `/task` switch) hands them to resume instead of paying the same reads
//! again. The contract pinned here: the rebuilt session, the in-memory
//! repairs and the durable repair writes are IDENTICAL to plain `resume` on
//! an identically seeded store, and every `None` field — or a `meta` row
//! that belongs to another session — falls back to the original store read.

use std::path::PathBuf;
use std::sync::Arc;

use opencoder_core::{ContentBlock, Message, Role};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_session::{resume, resume_with_prefetch, ResumePrefetch, SessionState};
use opencoder_store::{Store, SubagentStatus, SubagentTaskRecord};

mod common;
use common::*;

const PARENT: &str = "parent";
const CHILD: &str = "child";
const TASK_ID: &str = "task-stuck";
const BASH_USE_ID: &str = "bash-1";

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

/// An assistant turn carrying one non-`task` tool_use: after an interrupt it
/// is a plain dangling call that resume answers with a synthetic error result.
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

/// `resume_with_prefetch` on `id` with the shared mock (the caller decides
/// whether to unwrap or to assert the error).
async fn prefetched(
    store: &Arc<dyn Store>,
    id: &str,
    mock: &Arc<MockChatClient>,
    prefetch: ResumePrefetch,
) -> anyhow::Result<SessionState> {
    resume_with_prefetch(
        store.clone(),
        id,
        config("m"),
        mock.clone() as Arc<dyn ChatStream>,
        PathBuf::from("/tmp"),
        prefetch,
    )
    .await
}

/// `resume_with_prefetch` with the three rows read from the store right
/// before, exactly as the `/task` switch does.
async fn fully_prefetched(store: &Arc<dyn Store>, mock: &Arc<MockChatClient>) -> SessionState {
    let prefetch = ResumePrefetch {
        meta: store.get_session(PARENT).await.unwrap(),
        harness_runtime: store.harness_runtime(PARENT).await.unwrap(),
        subagent_tasks: Some(store.list_subagent_tasks(PARENT).await.unwrap()),
    };
    prefetched(store, PARENT, mock, prefetch).await.unwrap()
}

/// Structural transcript equality: ids and timestamps of synthetic rows are
/// generated per run, everything else must match message by message.
fn assert_same_transcript(actual: &[Message], expected: &[Message]) {
    assert_eq!(actual.len(), expected.len(), "message count");
    for (a, e) in actual.iter().zip(expected) {
        assert_eq!(a.role, e.role, "role");
        assert_eq!(a.synthetic, e.synthetic, "synthetic flag");
        assert_eq!(a.model, e.model, "model");
        assert_eq!(a.agent, e.agent, "agent");
        assert_eq!(
            format!("{:?}", a.blocks),
            format!("{:?}", e.blocks),
            "blocks"
        );
        if !a.synthetic {
            assert_eq!(a.id, e.id, "persisted message id");
        }
    }
}

/// The durable outcome of a resume on the seeded parent: the stuck task is
/// Cancelled, exactly one synthetic Tool message was appended (answering the
/// dangling `bash` call) and only the replayable `task` call stays open.
async fn assert_durable_repairs(store: &Arc<dyn Store>, n_before: usize) {
    let status = store
        .get_subagent_task(TASK_ID)
        .await
        .unwrap()
        .expect("task row")
        .status;
    assert_eq!(status, SubagentStatus::Cancelled, "stuck task repaired");
    let persisted = store.load_messages(PARENT).await.unwrap();
    assert_eq!(persisted.len(), n_before + 1, "one synthetic echo");
    let last = persisted.last().unwrap();
    assert_eq!(last.role, Role::Tool);
    assert!(last.synthetic);
    assert!(matches!(
        last.blocks.as_slice(),
        [ContentBlock::ToolResult { tool_use_id, is_error: true, .. }] if tool_use_id == BASH_USE_ID
    ));
    assert_eq!(
        dangling_tool_uses(&persisted),
        vec![TASK_ID.to_string()],
        "only the replayable task call stays open"
    );
}

/// The in-memory view a resume of the seeded parent must produce.
fn assert_repaired_view(session: &SessionState, n_before: usize) {
    assert_eq!(session.id, PARENT);
    assert_eq!(
        session.messages.len(),
        n_before + 1,
        "synthetic row folded in"
    );
    assert!(session.messages.last().unwrap().synthetic);
    assert_eq!(
        dangling_tool_uses(&session.messages),
        vec![TASK_ID.to_string()],
        "the task tool_use must stay open for the next-turn replay"
    );
}

#[tokio::test]
async fn prefetched_resume_matches_plain_resume_on_identically_seeded_stores() {
    let plain_store = mem_store().await;
    let fast_store = mem_store().await;
    let n_plain = seed_interrupted_parent(&plain_store).await;
    let n_fast = seed_interrupted_parent(&fast_store).await;
    assert_eq!(n_plain, n_fast, "fixture: identical seeds");
    let mock = Arc::new(MockChatClient::new());

    let plain = resume(
        plain_store.clone(),
        PARENT,
        config("m"),
        mock.clone() as Arc<dyn ChatStream>,
        PathBuf::from("/tmp"),
    )
    .await
    .unwrap();
    let fast = fully_prefetched(&fast_store, &mock).await;

    // Same session identity, routing and transcript as the plain path.
    assert_repaired_view(&plain, n_plain);
    assert_repaired_view(&fast, n_fast);
    assert_same_transcript(&fast.messages, &plain.messages);
    assert_eq!(fast.model, plain.model);
    assert_eq!(fast.agent.name, plain.agent.name);
    assert_eq!(fast.summary, plain.summary);
    assert_eq!(fast.summary_seq, plain.summary_seq);

    // Same durable writes: both stores end in the identical repaired state.
    assert_durable_repairs(&plain_store, n_plain).await;
    assert_durable_repairs(&fast_store, n_fast).await;
    let plain_persisted = plain_store.load_messages(PARENT).await.unwrap();
    let fast_persisted = fast_store.load_messages(PARENT).await.unwrap();
    assert_same_transcript(&fast_persisted, &plain_persisted);
    assert_eq!(mock.call_count(), 0, "resume never calls the LLM");
}

#[tokio::test]
async fn default_prefetch_reads_every_row_from_the_store() {
    let store = mem_store().await;
    let n_before = seed_interrupted_parent(&store).await;
    let mock = Arc::new(MockChatClient::new());

    let session = prefetched(&store, PARENT, &mock, ResumePrefetch::default())
        .await
        .unwrap();

    assert_repaired_view(&session, n_before);
    assert_durable_repairs(&store, n_before).await;
}

#[tokio::test]
async fn every_missing_row_falls_back_to_its_own_store_read() {
    // Every row prefetched except one, left `None` in turn: each variant
    // must still rebuild and repair exactly like the plain path.
    for missing in ["meta", "harness_runtime", "subagent_tasks"] {
        let store = mem_store().await;
        let n_before = seed_interrupted_parent(&store).await;
        let mock = Arc::new(MockChatClient::new());
        let mut prefetch = ResumePrefetch {
            meta: store.get_session(PARENT).await.unwrap(),
            harness_runtime: store.harness_runtime(PARENT).await.unwrap(),
            subagent_tasks: Some(store.list_subagent_tasks(PARENT).await.unwrap()),
        };
        match missing {
            "meta" => prefetch.meta = None,
            "harness_runtime" => prefetch.harness_runtime = None,
            _ => prefetch.subagent_tasks = None,
        }

        let session = prefetched(&store, PARENT, &mock, prefetch)
            .await
            .unwrap_or_else(|error| panic!("missing {missing}: {error:#}"));

        assert_repaired_view(&session, n_before);
        assert_durable_repairs(&store, n_before).await;
    }
}

#[tokio::test]
async fn meta_of_another_session_is_ignored_and_reread() {
    let store = mem_store().await;
    let n_before = seed_interrupted_parent(&store).await;
    let mock = Arc::new(MockChatClient::new());
    let foreign = opencoder_store::SessionMeta {
        agent: Some("explore".into()),
        model: Some("other/model".into()),
        ..session_meta("someone-else", "explore")
    };
    assert_ne!(foreign.id, PARENT, "fixture: a foreign row");

    let session = prefetched(
        &store,
        PARENT,
        &mock,
        ResumePrefetch {
            meta: Some(foreign),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // The stored row wins: a stale prefetch can never resurrect another
    // session's agent/model.
    assert_repaired_view(&session, n_before);
    assert_eq!(session.model, "m", "model comes from the stored row");
    assert_eq!(session.agent.name, "act", "agent comes from the stored row");
    assert_durable_repairs(&store, n_before).await;
}

#[tokio::test]
async fn absent_session_is_still_not_found_with_or_without_a_prefetched_row() {
    let store = mem_store().await;
    let mock = Arc::new(MockChatClient::new());
    let absent = "absent-session";

    for prefetch in [
        ResumePrefetch::default(),
        ResumePrefetch {
            meta: Some(session_meta("someone-else", "act")),
            ..Default::default()
        },
    ] {
        let error = prefetched(&store, absent, &mock, prefetch)
            .await
            .err()
            .expect("an absent session must fail");
        assert_eq!(
            error.to_string(),
            format!("session not found: {absent}"),
            "same error as the plain path"
        );
    }
    assert_eq!(mock.call_count(), 0, "resume never calls the LLM");
}

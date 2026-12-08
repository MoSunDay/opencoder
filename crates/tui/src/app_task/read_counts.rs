//! `/task` → Resume read accounting against a real store, and the view the
//! switch installs. The `CountingStore` spy wraps an in-memory `TursoStore`
//! seeded with a three-subagent target session. The contract pinned here: the
//! switch reads each of the target's session rows — session row, harness
//! runtime, subagent task rows — EXACTLY ONCE (resume, the transcript rebuild,
//! the `[sub x/x]` recompute and the watcher registry all share that read),
//! reads the old session's registry once and never touches its row; and the
//! transcript rebuilt from the prefetched rows is the very view the
//! store-reading replay produces.

use super::counting_store::CountingStore;
use super::load_failure::{attempt_switch, current_task, live_config};
use super::*;
use crate::chat::ChatBlock;
use opencoder_core::harness::{HarnessRuntime, SubtaskRef};
use opencoder_core::{ContentBlock, MessageUsage, Role};
use opencoder_session::SessionEvent;
use opencoder_store::{EventKind, SessionEventRecord, SessionMeta, TursoStore};

/// The live task before the switch: a session the store has no row for.
const OLD: &str = "current";
const TARGET: &str = "target";
/// Folded usage per registry entry, done and running alike. Σ = 1500 sits
/// above the children's own replayed spend (600), so the final `[tok cost]`
/// exposes the registry floor rather than the transcript sum.
const REGISTRY_TOKENS: u64 = 500;
const CHILDREN: usize = 3;

fn session_meta(id: &str) -> SessionMeta {
    SessionMeta {
        id: id.into(),
        agent: Some("act".into()),
        model: Some("m".into()),
        ..Default::default()
    }
}

fn child(n: usize) -> String {
    format!("child-t{n}")
}

fn subtask(id: &str, status: &str) -> SubtaskRef {
    SubtaskRef {
        execution_id: id.into(),
        kind: "agent".into(),
        capability_id: "cap".into(),
        question: "q".into(),
        status: status.into(),
        result_summary: None,
        tokens: REGISTRY_TOKENS,
        created_at: 0,
    }
}

/// Assistant turn dispatching child `n` through the `task` tool (tool_use id
/// = task id, the session's own convention), answered by [`tool_result`].
fn task_turn(n: usize) -> Message {
    let mut msg = Message::assistant(format!("a{n}"));
    msg.blocks
        .push(ContentBlock::text(format!("delegating {n}")));
    msg.blocks.push(ContentBlock::ToolUse {
        id: format!("t{n}"),
        name: "task".into(),
        input: serde_json::json!({"subagent_type": "explore", "prompt": "explore"}),
    });
    msg
}

fn tool_result(n: usize) -> Message {
    Message {
        provider_state: None,
        display: None,
        id: format!("r{n}"),
        role: Role::Tool,
        blocks: vec![ContentBlock::ToolResult {
            tool_use_id: format!("t{n}"),
            content: format!("result {n}"),
            is_error: false,
            images: Vec::new(),
        }],
        model: None,
        agent: None,
        usage: MessageUsage::default(),
        created_at: 0,
        synthetic: false,
    }
}

fn task_record(n: usize) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: format!("t{n}"),
        name: None,
        parent_session_id: TARGET.into(),
        child_session_id: child(n),
        parent_message_id: Some(format!("a{n}")),
        agent: "explore".into(),
        prompt: format!("job {n}"),
        result: Some(format!("done {n}")),
        status: SubagentStatus::Completed,
        ok: Some(true),
        started_at: 1000 + n as i64,
        completed_at: Some(1100 + n as i64),
    }
}

/// The child's own lifetime spend as the runner persists it (`LlmUsage` under
/// the child session id); `100 * n` tells the cards apart.
fn usage_event(n: usize) -> SessionEventRecord {
    SessionEventRecord {
        session_id: child(n),
        kind: EventKind::Step,
        payload: serde_json::to_value(SessionEvent::LlmUsage {
            total_tokens: 100 * n as u64,
            input_tokens: 0,
            output_tokens: 0,
        })
        .unwrap(),
        ts: n as i64,
        seq: None,
        sse_kind: Some("llm_usage".into()),
    }
}

/// A local target with three completed subagents (each with its own child
/// log) and a registry of two done + one running entry. Seeding goes through
/// the raw store, so none of it is recorded.
async fn seed_target(raw: &TursoStore) {
    raw.create_session(&session_meta(TARGET)).await.unwrap();
    raw.set_harness_runtime(
        TARGET,
        &HarnessRuntime {
            subtasks: vec![
                subtask("s1", "done"),
                subtask("s2", "done"),
                subtask("s3", "running"),
            ],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    raw.append_message(TARGET, &Message::user("u1", "run three subagents"))
        .await
        .unwrap();
    for n in 1..=CHILDREN {
        raw.append_message(TARGET, &task_turn(n)).await.unwrap();
        raw.append_message(TARGET, &tool_result(n)).await.unwrap();
        // The task row references its child session: the child exists first.
        raw.create_session(&session_meta(&child(n))).await.unwrap();
        raw.create_subagent_task(&task_record(n)).await.unwrap();
        raw.append_events(std::slice::from_ref(&usage_event(n)))
            .await
            .unwrap();
    }
}

/// `(task id, child session id, replayed child spend)` of every subagent
/// card, in transcript order.
fn cards(chat: &ChatView) -> Vec<(String, String, u64)> {
    chat.blocks
        .iter()
        .filter_map(|block| match block {
            ChatBlock::Subagent {
                id,
                child_session_id,
                view,
                ..
            } => Some((id.clone(), child_session_id.clone(), view.tokens_total)),
            _ => None,
        })
        .collect()
}

/// The per-switch read budget: one read of each target row, one read of the
/// old session's registry, nothing else on the old session.
fn assert_reads(spy: &CountingStore) {
    for method in ["get_session", "harness_runtime", "list_subagent_tasks"] {
        assert_eq!(
            spy.count(method, TARGET),
            1,
            "{method}({TARGET}) must be read exactly once per switch; log: {:?}",
            spy.log()
        );
    }
    assert_eq!(
        spy.count("harness_runtime", OLD),
        1,
        "the switch-away registry baseline is the old session's only read; log: {:?}",
        spy.log()
    );
    assert_eq!(
        spy.count("get_session", OLD),
        0,
        "the old session's row is never read; log: {:?}",
        spy.log()
    );
}

#[tokio::test]
async fn resume_switch_reads_each_target_row_once_and_installs_the_full_view() {
    let dir = tempfile::tempdir().unwrap();
    let _scope = opencoder_core::scoped_config_home(dir.path().join("config-home"));
    let (spy, store) = CountingStore::open().await;
    let config = live_config();
    std::fs::write(
        dir.path().join("opencoder.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    seed_target(spy.raw()).await;
    let client: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let initial = SessionState::new(
        OLD,
        resolve_agent("act").unwrap(),
        config.clone(),
        client.clone(),
        dir.path().to_path_buf(),
    );
    // The OLD task's sidecar actor is handed the raw store: the log describes
    // the switch alone.
    let mut task = current_task(&initial, spy.raw().clone());
    assert!(
        spy.log().is_empty(),
        "fixture: nothing reads through the spy before the switch"
    );

    let state = attempt_switch(
        &mut task,
        crate::task::TaskPick::Resume(TARGET.into()),
        dir.path(),
        &config,
        &client,
        &store,
    )
    .await
    .unwrap();

    assert_reads(&spy);

    assert_eq!(task.session_id, TARGET, "the live task is rebound");
    assert_eq!(
        state.registry.len(),
        CHILDREN,
        "the registry handed to the watcher is the one row the switch read"
    );
    assert_eq!(task.chat.subtask_total, 3);
    assert_eq!(task.chat.subtask_done, 2, "the running entry is not done");
    assert_eq!(
        cards(&task.chat),
        vec![
            ("t1".to_string(), "child-t1".to_string(), 100),
            ("t2".to_string(), "child-t2".to_string(), 200),
            ("t3".to_string(), "child-t3".to_string(), 300),
        ],
        "one card per record, in transcript order, each with its own child spend"
    );
    assert_eq!(
        task.chat.tokens_total, 1500,
        "`max(Σ children 600, registry floor 1500)`"
    );
}

#[tokio::test]
async fn prefetched_replay_is_the_store_reading_replay_without_the_row_reads() {
    let dir = tempfile::tempdir().unwrap();
    let _scope = opencoder_core::scoped_config_home(dir.path().join("config-home"));
    let (spy, store) = CountingStore::open().await;
    seed_target(spy.raw()).await;
    let messages = spy.raw().load_messages(TARGET).await.unwrap();

    let plain = crate::session_ui::replay_into_chat("act", &messages, &store, TARGET, 0).await;
    assert_eq!(spy.count("get_session", TARGET), 1);
    assert_eq!(spy.count("list_subagent_tasks", TARGET), 1);

    let meta = spy.raw().get_session(TARGET).await.unwrap();
    let tasks = spy.raw().list_subagent_tasks(TARGET).await.unwrap();
    let prefetched =
        crate::session_ui::replay_into_chat_with("act", &messages, &store, TARGET, 0, meta, tasks)
            .await;

    assert_eq!(
        spy.count("get_session", TARGET),
        1,
        "the prefetched replay adds no session-row read; log: {:?}",
        spy.log()
    );
    assert_eq!(
        spy.count("list_subagent_tasks", TARGET),
        1,
        "the prefetched replay adds no task-row read; log: {:?}",
        spy.log()
    );
    assert_eq!(cards(&prefetched), cards(&plain));
    assert_eq!(
        prefetched, plain,
        "same store, same messages: the prefetched replay IS the plain one"
    );
}

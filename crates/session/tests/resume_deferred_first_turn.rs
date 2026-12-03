//! Regression: the first user turn after a `resume_deferred` startup must not
//! hand the provider a dangling `task` tool_use while the deferred
//! `ResumeRepairs` cancel write has not landed yet (the TUI applies repairs
//! detached, so a contended store delays them). The in-memory session already
//! knows which rows were found stuck `Running` (`SessionState::stuck_task_ids`);
//! `replay_cancelled_tasks` + `reconcile_dangling_tool_uses` — the exact
//! sequence `run_with_registry` runs before recording new input — must treat
//! such a row as Cancelled: abandoned with a terminal result on the TUI's
//! direct-prompt path, replayed when nothing new arrived. A `Running` row that
//! is NOT in the stuck set (a child live in this process) stays untouched.

use std::path::PathBuf;
use std::sync::Arc;

use opencoder_core::{Config, ContentBlock, Message};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_session::dangling_tools::reconcile_dangling_tool_uses;
use opencoder_session::resume_replay::replay_cancelled_tasks;
use opencoder_session::{resume_deferred, SessionState};
use opencoder_store::{Store, SubagentStatus, SubagentTaskRecord};
use tokio_util::sync::CancellationToken;

mod common;
use common::*;

const PARENT: &str = "parent-race";
const CHILD: &str = "child-race";
const TASK_ID: &str = "task-race";

/// A parent interrupted mid-subagent: user turn + `task` dispatch, the task
/// row still `Running`, and a child transcript a replay could continue.
async fn seed_interrupted(store: &Arc<dyn Store>) {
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
        .append_message(CHILD, &Message::user("cu", "explore the codebase"))
        .await
        .unwrap();
    store
        .create_subagent_task(&SubagentTaskRecord {
            task_id: TASK_ID.into(),
            name: None,
            parent_session_id: PARENT.into(),
            child_session_id: CHILD.into(),
            parent_message_id: Some("a1".into()),
            agent: "explore".into(),
            prompt: "explore the codebase".into(),
            result: None,
            status: SubagentStatus::Running,
            ok: None,
            started_at: 0,
            completed_at: None,
        })
        .await
        .unwrap();
}

fn mock_client(script: &[&str]) -> Arc<MockChatClient> {
    Arc::new(MockChatClient::new().push_script(script.iter().map(|t| done_event(t)).collect()))
}

/// `resume_deferred` with the repairs deliberately NEVER applied: the store
/// keeps saying `Running`, exactly the window before `spawn_repairs` lands.
async fn deferred_without_repairs(
    store: &Arc<dyn Store>,
    mock: &Arc<MockChatClient>,
) -> SessionState {
    let (mut session, repairs) = resume_deferred(
        store.clone(),
        PARENT,
        Config {
            model: "m".into(),
            ..Config::default()
        },
        mock.clone() as Arc<dyn ChatStream>,
        PathBuf::from("/tmp"),
    )
    .await
    .unwrap();
    assert_eq!(
        repairs.cancel_task_ids,
        vec![TASK_ID.to_string()],
        "precondition: resume decided to cancel the stuck task"
    );
    drop(repairs);
    session.cancel = Some(CancellationToken::new());
    session
}

/// The runner's pre-input sequence from `run_with_registry` (`runner::entry`).
async fn pre_input_sequence(session: &mut SessionState, has_new_input: bool) {
    replay_cancelled_tasks(session, has_new_input).await;
    reconcile_dangling_tool_uses(session).await;
}

async fn task_status(store: &Arc<dyn Store>) -> SubagentStatus {
    store
        .get_subagent_task(TASK_ID)
        .await
        .unwrap()
        .expect("task row must exist")
        .status
}

fn count_tool_results(msgs: &[Message], tool_use_id: &str) -> usize {
    msgs.iter()
        .flat_map(|m| m.blocks.iter())
        .filter(|b| {
            matches!(
                b,
                ContentBlock::ToolResult { tool_use_id: id, .. } if id == tool_use_id
            )
        })
        .count()
}

/// TUI path: the user typed a new prompt before the detached cancel landed.
/// The stuck task must be abandoned (terminal `Failed` + one error
/// `tool_result`), exactly like a store-`Cancelled` task, so the first request
/// carries no unanswered `tool_use`.
#[tokio::test]
async fn first_turn_with_new_input_before_deferred_cancel_lands_abandons_stuck_task() {
    let store = mem_store().await;
    seed_interrupted(&store).await;
    let mock = mock_client(&["must not run"]);
    let mut session = deferred_without_repairs(&store, &mock).await;

    // Precondition: the repair has not landed; the row still reads Running.
    assert!(
        matches!(task_status(&store).await, SubagentStatus::Running),
        "precondition: deferred cancel must not have been applied"
    );
    assert_eq!(
        dangling_tool_uses(&session.messages),
        vec![TASK_ID.to_string()],
        "precondition: the task tool_use is still unanswered in memory"
    );

    pre_input_sequence(&mut session, true).await;

    assert_eq!(
        mock.call_count(),
        0,
        "a direct prompt must abandon the stuck child, not replay it"
    );
    assert!(
        matches!(task_status(&store).await, SubagentStatus::Failed),
        "stuck task must be terminal (abandoned), got {:?}",
        task_status(&store).await
    );
    assert!(
        dangling_tool_uses(&session.messages).is_empty(),
        "first request must not carry a dangling task tool_use: {:?}",
        dangling_tool_uses(&session.messages)
    );
    assert_eq!(
        count_tool_results(&session.messages, TASK_ID),
        1,
        "exactly one terminal tool_result for the stuck task"
    );
}

/// Web/headless path: no new input, nothing pending. The stuck child is
/// replayed to completion and its result backfilled BEFORE the first request.
#[tokio::test]
async fn first_turn_without_new_input_before_deferred_cancel_lands_replays_stuck_task() {
    let store = mem_store().await;
    seed_interrupted(&store).await;
    let mock = mock_client(&["found 3 files"]);
    let mut session = deferred_without_repairs(&store, &mock).await;

    pre_input_sequence(&mut session, false).await;

    assert_eq!(
        mock.call_count(),
        1,
        "without new input the stuck child must be replayed"
    );
    assert!(
        matches!(task_status(&store).await, SubagentStatus::Completed),
        "replayed task must be Completed, got {:?}",
        task_status(&store).await
    );
    assert!(
        dangling_tool_uses(&session.messages).is_empty(),
        "replayed task tool_use must be answered before the first request"
    );
    assert_eq!(count_tool_results(&session.messages, TASK_ID), 1);
}

/// Guard against over-reach: a `Running` row this process did NOT find stuck
/// at resume (a child live in THIS process) is neither replayed nor answered —
/// its result arrives when the live child finishes.
#[tokio::test]
async fn running_task_not_marked_stuck_is_left_for_its_live_child() {
    let store = mem_store().await;
    seed_interrupted(&store).await;
    let mock = mock_client(&["must not run"]);
    let agent = opencoder_core::resolve_agent("act").unwrap();
    let mut session = SessionState::new(
        PARENT,
        agent,
        Config {
            model: "m".into(),
            ..Config::default()
        },
        mock.clone() as Arc<dyn ChatStream>,
        PathBuf::from("/tmp"),
    )
    .with_store(store.clone());
    session.messages.push(parent_task_turn(&[TASK_ID]));
    session.cancel = Some(CancellationToken::new());
    assert!(
        session.stuck_task_ids.is_empty(),
        "precondition: a fresh in-process session has no stuck tasks"
    );

    pre_input_sequence(&mut session, true).await;

    assert_eq!(mock.call_count(), 0, "live child must not be touched");
    assert!(
        matches!(task_status(&store).await, SubagentStatus::Running),
        "live task row must stay Running"
    );
    assert_eq!(
        dangling_tool_uses(&session.messages),
        vec![TASK_ID.to_string()],
        "a live child's tool_use must stay open for its real result"
    );
}

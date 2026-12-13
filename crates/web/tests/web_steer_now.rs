//! Tests for `post_steer_now` (the queue panel's `>` button), mirroring the
//! TUI `steer_dispatch::resolve` table: running + pending steer soft-cancels
//! the parent turn, live children are hard-cancelled, nothing pending is a
//! token-free noop, and idle + pending starts an empty-prompt drain.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::response::IntoResponse;
use opencoder_core::{Config, ContentBlock};
use opencoder_llm::{ChatRequest, ChatStream, LlmEvent, MockChatClient};
use opencoder_store::{
    Delivery, SessionInput, SessionMeta, Store, SubagentStatus, SubagentTaskRecord, TursoStore,
    TASK_TYPE_NODE,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use opencoder_web::handle::SessionHandle;

/// Never-yielding stream: the drain stays parked inside the first request.
struct HangingStream {
    calls: AtomicUsize,
}

impl HangingStream {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl ChatStream for HangingStream {
    fn chat_stream(&self, _req: ChatRequest) -> anyhow::Result<mpsc::Receiver<LlmEvent>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel::<LlmEvent>(128);
        tokio::spawn(async move {
            std::future::pending::<()>().await;
            drop(tx);
        });
        Ok(rx)
    }
}

async fn state(sid: &str, client: Option<Arc<dyn ChatStream>>) -> Arc<opencoder_web::AppState> {
    state_with_task_type(sid, client, None).await
}

async fn state_with_task_type(
    sid: &str,
    client: Option<Arc<dyn ChatStream>>,
    task_type: Option<&str>,
) -> Arc<opencoder_web::AppState> {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: sid.into(),
            agent: Some("act".into()),
            model: Some("m/g".into()),
            task_type: task_type.map(|t| t.to_string()),
            created_at: 0,
            updated_at: 0,
            ..Default::default()
        })
        .await
        .unwrap();
    Arc::new(opencoder_web::AppState {
        config_home: None,
        client_override: client,
        brain: opencoder_web::api_brain::mock_brain(store.clone()),
        store,
        workdir: std::env::temp_dir(),
        handles: opencoder_web::handle::new_handle_map(),
        nodes: Arc::new(opencoder_web::nodes_state::NodeHub::new()),
        controls: Arc::new(opencoder_web::control_state::ControlHub::new()),
        team: opencoder_web::team_state::mock(),
        project: opencoder_web::ProjectService::new(),
    })
}

fn config() -> Config {
    Config {
        model: "test/model".into(),
        ..Default::default()
    }
}

async fn steer_now(
    state: &Arc<opencoder_web::AppState>,
    sid: &str,
) -> (axum::http::StatusCode, serde_json::Value) {
    let resp = opencoder_web::api_inputs::post_steer_now(
        State(state.clone()),
        Path(sid.to_string()),
        Some(axum::Extension(config())),
    )
    .await
    .into_response();
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

/// Seed a pending steer row directly on the store (bypassing admit_and_drain,
/// whose running path would itself fire the very tokens under test).
async fn seed_pending_steer(state: &opencoder_web::AppState, sid: &str, prompt: &str) {
    state
        .store
        .admit_input(&SessionInput {
            seq: None,
            id: uuid::Uuid::new_v4().to_string(),
            session_id: sid.to_string(),
            delivery: Delivery::Steer,
            prompt: prompt.into(),
            images: vec![],
            display_text: None,
            admitted_seq: 0,
            promoted_seq: None,
        })
        .await
        .unwrap();
}

async fn start_hanging_drain(
    state: &Arc<opencoder_web::AppState>,
    sid: &str,
    client: Arc<dyn ChatStream>,
) {
    opencoder_web::handle::admit_and_drain(
        state.handles.clone(),
        state.store.clone(),
        sid,
        "work".into(),
        vec![],
        Delivery::Steer,
        client,
        std::env::temp_dir(),
        config(),
    )
    .await
    .unwrap();
}

/// The drain's loop-top claims its own admitted steer before the first LLM
/// call, so pending-row assertions must wait until the stream is engaged.
async fn wait_stream_call(hang: &HangingStream) {
    for _ in 0..400 {
        if hang.calls() >= 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the drain never reached its first LLM call");
}

async fn handle_of(state: &opencoder_web::AppState, sid: &str) -> Arc<SessionHandle> {
    loop {
        if let Some(h) = state.handles.lock().await.get(sid) {
            return h.clone();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn running_with_pending_steer_fires_turn_cancel() {
    let sid = "steer-now-running";
    let hang = HangingStream::new();
    let state = state(sid, Some(hang.clone())).await;
    start_hanging_drain(&state, sid, hang.clone()).await;
    let handle = handle_of(&state, sid).await;
    wait_stream_call(&hang).await;
    seed_pending_steer(&state, sid, "redirect now").await;

    let (status, v) = steer_now(&state, sid).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    assert_eq!(v["action"], "steered");
    // The parent's CURRENT turn is interrupted (soft cancel), so the boundary
    // absorbs the pending steer — never a hard abort.
    assert!(
        handle.turn_cancel.lock().unwrap().is_cancelled(),
        "turn_cancel must fire for a pending steer"
    );
    assert!(
        !handle.cancel.lock().await.is_cancelled(),
        "the hard cancel token must stay untouched"
    );
    handle.cancel.lock().await.cancel();
}

#[tokio::test]
async fn running_with_children_fires_child_cancels() {
    let sid = "steer-now-children";
    let hang = HangingStream::new();
    let state = state(sid, Some(hang.clone())).await;
    start_hanging_drain(&state, sid, hang.clone()).await;
    let handle = handle_of(&state, sid).await;
    let child = CancellationToken::new();
    handle
        .child_cancels
        .lock()
        .unwrap()
        .insert("call-1".into(), child.clone());

    wait_stream_call(&hang).await;

    let (status, v) = steer_now(&state, sid).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    assert_eq!(v["action"], "cancelled_children");
    assert!(child.is_cancelled(), "live children must be hard-cancelled");
    assert!(
        !handle.turn_cancel.lock().unwrap().is_cancelled(),
        "without a pending steer the parent turn is NOT interrupted"
    );
    handle.cancel.lock().await.cancel();
}

#[tokio::test]
async fn running_with_nothing_pending_is_noop_and_fires_nothing() {
    let sid = "steer-now-noop";
    let hang = HangingStream::new();
    let state = state(sid, Some(hang.clone())).await;
    start_hanging_drain(&state, sid, hang.clone()).await;
    let handle = handle_of(&state, sid).await;
    wait_stream_call(&hang).await;

    let (status, v) = steer_now(&state, sid).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    assert_eq!(v["action"], "noop");
    assert!(!handle.turn_cancel.lock().unwrap().is_cancelled());
    assert!(handle.child_cancels.lock().unwrap().is_empty());
    assert!(!handle.cancel.lock().await.is_cancelled());
    handle.cancel.lock().await.cancel();
}

#[tokio::test]
async fn idle_with_pending_starts_drain_and_consumes_rows() {
    let sid = "steer-now-idle";
    let mock: Arc<dyn ChatStream> =
        Arc::new(
            MockChatClient::new().with_default(vec![LlmEvent::Completed {
                text: "absorbed".into(),
                tool_calls: vec![],
                usage: None,
            }]),
        );
    let state = state(sid, Some(mock.clone())).await;
    seed_pending_steer(&state, sid, "absorb me").await;

    let (status, v) = steer_now(&state, sid).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    assert_eq!(v["action"], "started");

    // The empty-prompt drain consumes the pending steer and settles idle.
    let mut consumed = false;
    for _ in 0..400 {
        if state
            .store
            .pending_inputs(sid, Delivery::Steer)
            .await
            .unwrap()
            .is_empty()
        {
            consumed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        consumed,
        "pending steer must be consumed by the started drain"
    );
    let kinds: Vec<String> = state
        .store
        .events_after(sid, 0)
        .await
        .unwrap()
        .iter()
        .filter_map(|r| r.sse_kind.clone())
        .collect();
    assert!(
        kinds.iter().any(|k| k == "steer_consumed"),
        "expected steer_consumed; got {kinds:?}"
    );
    let mut idle = false;
    for _ in 0..400 {
        if let Some(h) = state.handles.lock().await.get(sid) {
            if !h.draining.load(Ordering::SeqCst) {
                idle = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(idle, "the drain must complete");
    let replied = state
        .store
        .load_messages(sid)
        .await
        .unwrap()
        .iter()
        .any(|m| {
            m.blocks
                .iter()
                .any(|b| matches!(b, ContentBlock::Text { text } if text.contains("absorbed")))
        });
    assert!(replied, "the absorbed steer must be answered by the drain");
}

#[tokio::test]
async fn idle_with_nothing_pending_is_noop() {
    let sid = "steer-now-idle-noop";
    let mock: Arc<dyn ChatStream> = Arc::new(MockChatClient::new().with_default(vec![]));
    let state = state(sid, Some(mock)).await;

    let (status, v) = steer_now(&state, sid).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    assert_eq!(v["action"], "noop");
    // No drain must have been spawned (lock_session_lifecycle get-or-creates
    // the handle, so "noop" reads as not-draining, not as absent).
    let h = handle_of(&state, sid).await;
    assert!(!h.draining.load(Ordering::SeqCst));
    assert!(
        state.store.events_after(sid, 0).await.unwrap().is_empty(),
        "a noop must not start a run (no events persisted)"
    );
}

#[tokio::test]
async fn node_session_is_409() {
    let sid = "steer-now-node";
    let state = state_with_task_type(sid, None, Some(TASK_TYPE_NODE)).await;
    seed_pending_steer(&state, sid, "pending").await;

    let (status, v) = steer_now(&state, sid).await;
    assert_eq!(status, axum::http::StatusCode::CONFLICT, "{v}");
    assert_eq!(v["ok"], false);
    // Nothing was consumed by the refused request.
    assert_eq!(
        state
            .store
            .pending_inputs(sid, Delivery::Steer)
            .await
            .unwrap()
            .len(),
        1
    );
}

/// A completed subagent row never blocks steer-now (documents the scope split
/// with the per-task cancel endpoint, which 409s on non-Running rows).
#[tokio::test]
async fn running_with_completed_child_record_still_steers_parent() {
    let sid = "steer-now-stale-child";
    let hang = HangingStream::new();
    let state = state(sid, Some(hang.clone())).await;
    start_hanging_drain(&state, sid, hang.clone()).await;
    let handle = handle_of(&state, sid).await;
    // A stale registry entry whose record already completed — the registry is
    // the live source, so a finished child must not read as "has children".
    handle.child_cancels.lock().unwrap().remove("call-1");
    // subagent rows FK to a real child session.
    state
        .store
        .create_session(&SessionMeta {
            id: format!("{sid}-child"),
            ..Default::default()
        })
        .await
        .unwrap();
    let rec = SubagentTaskRecord {
        task_id: "call-1".into(),
        name: None,
        parent_session_id: sid.into(),
        child_session_id: format!("{sid}-child"),
        parent_message_id: None,
        agent: "explore".into(),
        prompt: "t".into(),
        result: None,
        status: SubagentStatus::Completed,
        ok: Some(true),
        started_at: 0,
        completed_at: None,
    };
    state.store.create_subagent_task(&rec).await.unwrap();
    // Seed only after the stream is engaged: the drain's loop-top claim would
    // otherwise absorb this row before steer_now ever sees it.
    wait_stream_call(&hang).await;
    seed_pending_steer(&state, sid, "go").await;

    let (_, v) = steer_now(&state, sid).await;
    assert_eq!(v["action"], "steered", "empty registry is not 'children'");
    handle.cancel.lock().await.cancel();
}

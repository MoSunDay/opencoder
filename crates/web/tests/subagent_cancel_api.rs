//! Functional tests for the `post_subagent_cancel` HTTP handler: the
//! confirmed second click of the SPA's double-click `✕ cancel` (TUI parity).
//! A Running task with a live cancel token fires the token and answers 200;
//! unknown / foreign tasks are 404, non-Running records are 409, and a stale
//! Running row without a live token is 409 "subagent is no longer running".

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::Router;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use uuid::Uuid;

use opencoder_store::{SessionMeta, Store, SubagentStatus, SubagentTaskRecord, TursoStore};

/// Thin router over a shared in-memory store (mirrors subagent_steer_api.rs).
async fn app() -> (Router, Arc<opencoder_web::AppState>) {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let state = Arc::new(opencoder_web::AppState {
        config_home: None,
        client_override: None,
        brain: opencoder_web::api_brain::mock_brain(store.clone()),
        store: store.clone(),
        workdir: std::env::temp_dir(),
        handles: opencoder_web::handle::new_handle_map(),
        nodes: Arc::new(opencoder_web::nodes_state::NodeHub::new()),
        controls: Arc::new(opencoder_web::control_state::ControlHub::new()),
        team: opencoder_web::team_state::mock(),
        project: opencoder_web::ProjectService::new(),
    });
    let app = Router::new()
        .route(
            "/api/sessions/:id/subagents/:task_id/cancel",
            post(opencoder_web::api_subagents::post_subagent_cancel),
        )
        .with_state(state.clone());
    (app, state)
}

async fn seed_session(state: &opencoder_web::AppState, sid: &str) {
    state
        .store
        .create_session(&SessionMeta {
            id: sid.to_string(),
            title: None,
            agent: Some("act".into()),
            model: Some("m/g".into()),
            workdir_hash: None,
            created_at: 0,
            updated_at: 0,
            summary: None,
            summary_seq: None,
            summary_images: vec![],
            handoff_seq: None,
            handoff_plan: None,
            skill: None,
            task_type: None,
            requirement: None,
            kind: None,
        })
        .await
        .unwrap();
}

async fn seed_subagent(
    state: &opencoder_web::AppState,
    parent_sid: &str,
    child_sid: &str,
    task_id: &str,
    status: SubagentStatus,
) {
    seed_session(state, parent_sid).await;
    seed_session(state, child_sid).await;
    let rec = SubagentTaskRecord {
        task_id: task_id.to_string(),
        name: None,
        parent_session_id: parent_sid.to_string(),
        child_session_id: child_sid.to_string(),
        parent_message_id: None,
        agent: "explore".into(),
        prompt: "test".into(),
        result: None,
        status,
        ok: None,
        started_at: 0,
        completed_at: None,
    };
    state.store.create_subagent_task(&rec).await.unwrap();
}

/// Register a LIVE hard-cancel token for `task_id` on the parent's handle.
async fn seed_live_token(state: &opencoder_web::AppState, parent_sid: &str) -> CancellationToken {
    let handle = opencoder_web::handle::SessionHandle::new();
    let token = CancellationToken::new();
    handle
        .child_cancels
        .lock()
        .unwrap()
        .insert("placeholder".to_string(), token.clone());
    state
        .handles
        .lock()
        .await
        .insert(parent_sid.to_string(), handle);
    token
}

async fn post_cancel(app: Router, parent_sid: &str, task_id: &str) -> axum::response::Response {
    app.oneshot(
        Request::builder()
            .method("POST")
            .uri(format!(
                "/api/sessions/{parent_sid}/subagents/{task_id}/cancel"
            ))
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .unwrap()
}

async fn body_json(resp: axum::response::Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn cancel_running_subagent_with_live_token_fires_and_returns_ok() {
    let (app, state) = app().await;
    let parent = Uuid::new_v4().to_string();
    let child = Uuid::new_v4().to_string();
    let task = Uuid::new_v4().to_string();
    seed_subagent(&state, &parent, &child, &task, SubagentStatus::Running).await;

    // The runner registers the hard-cancel token under the call id BEFORE any
    // child work starts; seed that same shape on the live handle.
    let handle = opencoder_web::handle::SessionHandle::new();
    let token = CancellationToken::new();
    handle
        .child_cancels
        .lock()
        .unwrap()
        .insert(task.clone(), token.clone());
    state.handles.lock().await.insert(parent.clone(), handle);

    let resp = post_cancel(app, &parent, &task).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let v = body_json(resp).await;
    assert_eq!(v["ok"], true);
    assert!(token.is_cancelled(), "the child cancel token must be fired");
}

#[tokio::test]
async fn cancel_unknown_or_foreign_task_is_404() {
    let (app, state) = app().await;
    let parent = Uuid::new_v4().to_string();
    let child = Uuid::new_v4().to_string();
    let task = Uuid::new_v4().to_string();
    seed_subagent(&state, &parent, &child, &task, SubagentStatus::Running).await;
    seed_live_token(&state, &parent).await;

    // Unknown id under the right parent.
    let resp = post_cancel(app.clone(), &parent, &Uuid::new_v4().to_string()).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Foreign: the task exists but belongs to ANOTHER parent session.
    let other = Uuid::new_v4().to_string();
    seed_session(&state, &other).await;
    let resp = post_cancel(app, &other, &task).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn cancel_non_running_task_is_409() {
    let (app, state) = app().await;
    for status in [
        SubagentStatus::Completed,
        SubagentStatus::Failed,
        SubagentStatus::Cancelled,
    ] {
        let parent = Uuid::new_v4().to_string();
        let child = Uuid::new_v4().to_string();
        let task = Uuid::new_v4().to_string();
        seed_subagent(&state, &parent, &child, &task, status).await;
        seed_live_token(&state, &parent).await;
        let resp = post_cancel(app.clone(), &parent, &task).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT, "{status:?}");
        let v = body_json(resp).await;
        assert_eq!(v["ok"], false);
    }
}

#[tokio::test]
async fn cancel_stale_running_row_without_live_token_is_409() {
    let (app, state) = app().await;
    let parent = Uuid::new_v4().to_string();
    let child = Uuid::new_v4().to_string();
    let task = Uuid::new_v4().to_string();
    seed_subagent(&state, &parent, &child, &task, SubagentStatus::Running).await;
    // No live handle at all: the drain that owned the child is gone (server
    // restart / evicted handle) while the row still says Running.
    let resp = post_cancel(app.clone(), &parent, &task).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let v = body_json(resp).await;
    assert_eq!(v["error"], "subagent is no longer running");

    // Same refusal with a live handle that holds only a FOREIGN call id: the
    // parent is running, but this child's token was never registered (or was
    // already torn down).
    let handle = opencoder_web::handle::SessionHandle::new();
    let token = CancellationToken::new();
    handle
        .child_cancels
        .lock()
        .unwrap()
        .insert(Uuid::new_v4().to_string(), token.clone());
    state.handles.lock().await.insert(parent.clone(), handle);
    let resp = post_cancel(app, &parent, &task).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert!(!token.is_cancelled(), "no token may fire for a stale row");
}

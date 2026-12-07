//! Functional tests for the `post_subagent_steer` HTTP handler.
//!
//! These exercise the steer endpoint directly (no network) against a real
//! turso store, asserting the behavioral contracts:
//! - `steer_running_subagent_returns_ok`: a Running task admits a steer to the
//!   child session's pending queue and returns the `admitted_seq`.
//! - `steer_{completed,failed,cancelled}_subagent_returns_409`: a non-running
//!   task is rejected with 409 Conflict (no input admitted).
//! - `steer_nonexistent_task_returns_404`: a missing task_id is rejected 404.
//!
//! The `app()` builder + store seeding mirror the patterns in `web_contract.rs`,
//! restricted to the single subagent-steer route under test.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::Router;
use tower::ServiceExt;
use uuid::Uuid;

use opencoder_store::{
    Delivery, SessionMeta, Store, SubagentStatus, SubagentTaskRecord, TursoStore,
};

/// Build a thin test router exposing only the subagent steer route over a
/// shared in-memory store (mirrors the `app()` pattern in web_contract.rs).
async fn app() -> (Router, Arc<opencoder_web::AppState>) {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let workdir = std::env::temp_dir();
    let state = Arc::new(opencoder_web::AppState {
        config_home: None,
        client_override: None,
        brain: opencoder_web::api_brain::mock_brain(store.clone()),
        store: store.clone(),
        workdir,
        handles: opencoder_web::handle::new_handle_map(),
        nodes: Arc::new(opencoder_web::nodes_state::NodeHub::new()),
        controls: Arc::new(opencoder_web::control_state::ControlHub::new()),
        team: opencoder_web::team_state::mock(),
        project: opencoder_web::ProjectService::new(),
    });
    let app = Router::new()
        .route(
            "/api/sessions/:id/subagents/:task_id/steer",
            post(opencoder_web::api::post_subagent_steer),
        )
        .with_state(state.clone());
    (app, state)
}

/// Seed a session row with a minimal valid meta.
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

/// Seed parent + child sessions and a subagent task with the given status.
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

async fn seed_live_gate(state: &opencoder_web::AppState, parent_sid: &str, task_id: &str) {
    let handle = opencoder_web::handle::SessionHandle::new();
    handle.child_steer_gates.lock().unwrap().insert(
        task_id.to_string(),
        opencoder_session::SubagentSteerGate::new(),
    );
    state
        .handles
        .lock()
        .await
        .insert(parent_sid.to_string(), handle);
}

/// POST a steer request and return the response. Centralized so every test
/// shares the exact same request shape.
async fn post_steer(app: Router, parent_sid: &str, task_id: &str) -> axum::response::Response {
    let body = serde_json::json!({"prompt": "redirect here", "images": []});
    app.oneshot(
        Request::builder()
            .method("POST")
            .uri(format!(
                "/api/sessions/{parent_sid}/subagents/{task_id}/steer"
            ))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn steer_running_subagent_returns_ok() {
    let (app, state) = app().await;
    let parent_sid = Uuid::new_v4().to_string();
    let child_sid = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    seed_subagent(
        &state,
        &parent_sid,
        &child_sid,
        &task_id,
        SubagentStatus::Running,
    )
    .await;
    seed_live_gate(&state, &parent_sid, &task_id).await;

    let resp = post_steer(app, &parent_sid, &task_id).await;
    assert_eq!(resp.status(), StatusCode::OK);

    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], true);
    let seq = v["admitted_seq"].as_i64().unwrap();
    assert!(seq > 0, "admitted_seq should be positive, got {seq}");

    // The steer must land on the *child* session's pending steer queue.
    let pending = state
        .store
        .pending_inputs(&child_sid, Delivery::Steer)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].prompt, "redirect here");
    assert_eq!(pending[0].admitted_seq, seq);
}

#[tokio::test]
async fn mode_command_to_running_subagent_is_rejected_without_admission() {
    let (app, state) = app().await;
    let parent_sid = Uuid::new_v4().to_string();
    let child_sid = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    seed_subagent(
        &state,
        &parent_sid,
        &child_sid,
        &task_id,
        SubagentStatus::Running,
    )
    .await;
    seed_live_gate(&state, &parent_sid, &task_id).await;
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/sessions/{parent_sid}/subagents/{task_id}/steer"
                ))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"prompt":"/plan later","images":[]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(state
        .store
        .pending_inputs(&child_sid, Delivery::Steer)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn steer_running_row_without_live_gate_returns_409_and_does_not_admit() {
    let (app, state) = app().await;
    let parent_sid = Uuid::new_v4().to_string();
    let child_sid = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    seed_subagent(
        &state,
        &parent_sid,
        &child_sid,
        &task_id,
        SubagentStatus::Running,
    )
    .await;

    let resp = post_steer(app, &parent_sid, &task_id).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    assert!(state
        .store
        .pending_inputs(&child_sid, Delivery::Steer)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn steer_completed_subagent_returns_409() {
    let (app, state) = app().await;
    let parent_sid = Uuid::new_v4().to_string();
    let child_sid = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    seed_subagent(
        &state,
        &parent_sid,
        &child_sid,
        &task_id,
        SubagentStatus::Completed,
    )
    .await;

    let resp = post_steer(app, &parent_sid, &task_id).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], false);

    // Nothing should have been admitted to the child.
    let pending = state
        .store
        .pending_inputs(&child_sid, Delivery::Steer)
        .await
        .unwrap();
    assert!(
        pending.is_empty(),
        "no steer should be admitted for a completed task"
    );
}

#[tokio::test]
async fn steer_failed_subagent_returns_409() {
    let (app, state) = app().await;
    let parent_sid = Uuid::new_v4().to_string();
    let child_sid = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    seed_subagent(
        &state,
        &parent_sid,
        &child_sid,
        &task_id,
        SubagentStatus::Failed,
    )
    .await;

    let resp = post_steer(app, &parent_sid, &task_id).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], false);

    let pending = state
        .store
        .pending_inputs(&child_sid, Delivery::Steer)
        .await
        .unwrap();
    assert!(
        pending.is_empty(),
        "no steer should be admitted for a failed task"
    );
}

#[tokio::test]
async fn steer_cancelled_subagent_returns_409() {
    let (app, state) = app().await;
    let parent_sid = Uuid::new_v4().to_string();
    let child_sid = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    seed_subagent(
        &state,
        &parent_sid,
        &child_sid,
        &task_id,
        SubagentStatus::Cancelled,
    )
    .await;

    let resp = post_steer(app, &parent_sid, &task_id).await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], false);

    let pending = state
        .store
        .pending_inputs(&child_sid, Delivery::Steer)
        .await
        .unwrap();
    assert!(
        pending.is_empty(),
        "no steer should be admitted for a cancelled task"
    );
}

#[tokio::test]
async fn steer_nonexistent_task_returns_404() {
    let (app, state) = app().await;
    let parent_sid = Uuid::new_v4().to_string();
    seed_session(&state, &parent_sid).await;
    // A task_id that was never created.
    let task_id = Uuid::new_v4().to_string();

    let resp = post_steer(app, &parent_sid, &task_id).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], false);
}

/// A steer body carrying a local path (or any non data-URI/http(s) image) is
/// a 400 BEFORE admission: the child queue stays untouched.
#[tokio::test]
async fn steer_rejects_path_images() {
    let (app, state) = app().await;
    let parent_sid = Uuid::new_v4().to_string();
    let child_sid = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    seed_subagent(
        &state,
        &parent_sid,
        &child_sid,
        &task_id,
        SubagentStatus::Running,
    )
    .await;
    seed_live_gate(&state, &parent_sid, &task_id).await;

    let body = serde_json::json!({"prompt": "look at this", "images": ["/tmp/a.png"]});
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/sessions/{parent_sid}/subagents/{task_id}/steer"
                ))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(v["error"]
        .as_str()
        .unwrap_or_default()
        .contains("local paths"));
    let pending = state
        .store
        .pending_inputs(&child_sid, Delivery::Steer)
        .await
        .unwrap();
    assert!(
        pending.is_empty(),
        "rejected steer must not admit: {pending:?}"
    );
}

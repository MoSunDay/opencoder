//! Integration tests for session-scoped `/api/sessions/:id/bg*` endpoints:
//! list (empty, merged DB + live, no output_path leak), 404 missing session,
//! paginated output, cross-session ownership isolation, single-shell cancel,
//! 409 non-running / stale / synthetic node session refusal, role authorization
//! (Viewer reads OK, Viewer cancel 403, Editor cancel allowed), and legacy
//! `/api/bg` + `/api/bg/stop` backwards compatibility.

mod support;

use std::sync::Arc;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use opencoder_core::identity::{token_hash, Role};
use opencoder_core::{Tool, ToolContext};
use opencoder_session::list_live_bg_shells;
use opencoder_session::tools::bash::BashTool;
use opencoder_store::{
    BgShellRecord, BgShellStatus, SessionMeta, Store, TursoStore, TASK_TYPE_NODE,
};

const SEED_TOKEN: &str = "seed-test-token";
const VIEWER_TOKEN: &str = "viewer-test-token";
const EDITOR_TOKEN: &str = "editor-test-token";

async fn build_test_app() -> (Router, Arc<opencoder_web::AppState>) {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    for (u, tok, role) in [
        ("viewer-u", VIEWER_TOKEN, Role::Viewer),
        ("editor-u", EDITOR_TOKEN, Role::Editor),
    ] {
        store
            .create_user(u, &token_hash(tok), role, 1)
            .await
            .unwrap();
    }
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
    let app = opencoder_web::build_app(state.clone(), Some(SEED_TOKEN.to_string()), false);
    (app, state)
}

async fn seed_session(state: &opencoder_web::AppState, sid: &str, task_type: Option<&str>) {
    state
        .store
        .create_session(&SessionMeta {
            id: sid.to_string(),
            agent: Some("act".into()),
            model: Some("m/g".into()),
            task_type: task_type.map(str::to_string),
            ..Default::default()
        })
        .await
        .unwrap();
}

async fn seed_bg(
    state: &opencoder_web::AppState,
    sid: &str,
    bg_id: &str,
    status: BgShellStatus,
    output_path: &str,
    exit_code: Option<i32>,
) {
    state
        .store
        .create_bg_shell(&BgShellRecord {
            bg_id: bg_id.into(),
            session_id: sid.into(),
            command: format!("cmd {bg_id}"),
            workdir: "/tmp".into(),
            pid: 9901,
            status,
            exit_code,
            output_path: output_path.into(),
            started_at: 1_000,
            completed_at: (status != BgShellStatus::Running).then_some(2_000),
            summary: (status != BgShellStatus::Running).then(|| "ok".into()),
        })
        .await
        .unwrap();
}

async fn call_json(
    app: &Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = support::authed_req(method, uri, token, body.map(|v| v.to_string()));
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn list_empty_404_and_no_output_path_exposure() {
    let (app, state) = build_test_app().await;
    let dir = tempfile::tempdir().unwrap();
    let log_file = dir.path().join("bg_done.log");
    std::fs::write(&log_file, "line1\nline2\n").unwrap();

    let (st, _) = call_json(&app, "GET", "/api/sessions/no-such/bg", SEED_TOKEN, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    seed_session(&state, "s-empty", None).await;
    let (st, body) = call_json(&app, "GET", "/api/sessions/s-empty/bg", SEED_TOKEN, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["shells"].as_array().unwrap().len(), 0);

    seed_bg(
        &state,
        "s-empty",
        "bg_done_1",
        BgShellStatus::Completed,
        &log_file.to_string_lossy(),
        Some(0),
    )
    .await;

    let (st, body) = call_json(&app, "GET", "/api/sessions/s-empty/bg", SEED_TOKEN, None).await;
    assert_eq!(st, StatusCode::OK);
    let shells = body["shells"].as_array().unwrap();
    assert_eq!(shells.len(), 1);
    assert_eq!(shells[0]["id"], "bg_done_1");
    assert_eq!(shells[0]["bg_id"], "bg_done_1");
    assert_eq!(shells[0]["status"], "completed");
    assert_eq!(shells[0]["output_bytes"], 12);
    assert!(
        shells[0].get("output_path").is_none(),
        "API must not leak host output_path: {}",
        shells[0]
    );
}

#[tokio::test]
async fn output_pagination_and_cross_session_isolation() {
    let (app, state) = build_test_app().await;
    seed_session(&state, "s-owner", None).await;
    seed_session(&state, "s-other", None).await;

    let dir = tempfile::tempdir().unwrap();
    let log_file = dir.path().join("paged.log");
    std::fs::write(&log_file, "L1\nL2\nL3\nL4\nL5\n").unwrap();
    seed_bg(
        &state,
        "s-owner",
        "bg_pg",
        BgShellStatus::Completed,
        &log_file.to_string_lossy(),
        Some(0),
    )
    .await;

    let (st, p1) = call_json(
        &app,
        "GET",
        "/api/sessions/s-owner/bg/bg_pg/output?offset=1&limit=2",
        SEED_TOKEN,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(p1["id"], "bg_pg");
    assert_eq!(p1["status"], "completed");
    assert_eq!(p1["exit_code"], 0);
    assert_eq!(p1["total_lines"], 5);
    assert_eq!(p1["offset"], 1);
    assert_eq!(p1["limit"], 2);
    assert_eq!(p1["has_more"], true);
    let c1 = p1["content"].as_str().unwrap();
    assert!(
        c1.contains("L1") && c1.contains("L2") && !c1.contains("L3"),
        "{c1}"
    );

    let (st, p2) = call_json(
        &app,
        "GET",
        "/api/sessions/s-owner/bg/bg_pg/output?offset=4&limit=5",
        SEED_TOKEN,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(p2["has_more"], false);
    let c2 = p2["content"].as_str().unwrap();
    assert!(
        c2.contains("L4") && c2.contains("L5") && !c2.contains("L3"),
        "{c2}"
    );

    // Cross-session read MUST return 404.
    let (st, _) = call_json(
        &app,
        "GET",
        "/api/sessions/s-other/bg/bg_pg/output?offset=1&limit=10",
        SEED_TOKEN,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn cancel_live_finished_stale_foreign_node_and_role_gates() {
    let (app, state) = build_test_app().await;
    let (sid, foreign, node_sid) = ("s-cancel-live", "s-cancel-foreign", "s-cancel-node");
    seed_session(&state, sid, None).await;
    seed_session(&state, foreign, None).await;
    seed_session(&state, node_sid, Some(TASK_TYPE_NODE)).await;

    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext {
        extra_env: vec![],
        session_id: sid.into(),
        message_id: "m-1".into(),
        agent: "act".into(),
        working_dir: dir.path().to_path_buf(),
        max_output: 100_000,
        proxy: None,
        tools_path: None,
    };
    let out = BashTool::default()
        .execute(json!({ "command": "sleep 30", "background": true }), &ctx)
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.content);
    let live = list_live_bg_shells(sid);
    assert_eq!(live.len(), 1);
    let bg_id = live[0].bg_id.clone();
    seed_bg(
        &state,
        sid,
        &bg_id,
        BgShellStatus::Running,
        &live[0].output_path.to_string_lossy(),
        None,
    )
    .await;

    // Viewer can read list & output (200), but CANNOT cancel (403).
    assert_eq!(
        call_json(
            &app,
            "GET",
            &format!("/api/sessions/{sid}/bg"),
            VIEWER_TOKEN,
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call_json(
            &app,
            "GET",
            &format!("/api/sessions/{sid}/bg/{bg_id}/output"),
            VIEWER_TOKEN,
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call_json(
            &app,
            "POST",
            &format!("/api/sessions/{sid}/bg/{bg_id}/cancel"),
            VIEWER_TOKEN,
            Some(json!({}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Foreign session -> 404; synthetic node session -> 409.
    assert_eq!(
        call_json(
            &app,
            "POST",
            &format!("/api/sessions/{foreign}/bg/{bg_id}/cancel"),
            EDITOR_TOKEN,
            Some(json!({}))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call_json(
            &app,
            "POST",
            &format!("/api/sessions/{node_sid}/bg/{bg_id}/cancel"),
            EDITOR_TOKEN,
            Some(json!({}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );

    // Editor cancels live shell -> 200 { ok: true }; repeat -> 409.
    let (st, body) = call_json(
        &app,
        "POST",
        &format!("/api/sessions/{sid}/bg/{bg_id}/cancel"),
        EDITOR_TOKEN,
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "body={body}");
    assert_eq!(body["ok"], true);
    assert_eq!(
        call_json(
            &app,
            "POST",
            &format!("/api/sessions/{sid}/bg/{bg_id}/cancel"),
            EDITOR_TOKEN,
            Some(json!({}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );

    // Stale Running row without live handle -> 409.
    seed_bg(
        &state,
        sid,
        "bg_stale",
        BgShellStatus::Running,
        "/tmp/nonexistent.log",
        None,
    )
    .await;
    assert_eq!(
        call_json(
            &app,
            "POST",
            &format!("/api/sessions/{sid}/bg/bg_stale/cancel"),
            SEED_TOKEN,
            Some(json!({}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );

    // Legacy /api/bg & /api/bg/stop remain backwards-compatible.
    let (st, legacy) = call_json(&app, "GET", "/api/bg", SEED_TOKEN, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(legacy.get("processes").is_some());
    let (st, stopped) = call_json(&app, "POST", "/api/bg/stop", SEED_TOKEN, Some(json!({}))).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(stopped["ok"], true);
}

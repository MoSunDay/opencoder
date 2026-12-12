//! Server-mode `/api/workspace/files` & `/api/workspace/file` node-relay contract tests:
//! validates traversal preflight (400), offline/missing node handling (503), and
//! read-only RBAC enforcement (Viewer/Editor GET allowed to reach relay, POST refused 403).

use axum::{body::Body, http::Request};
use serde_json::{json, Value};
use tower::ServiceExt;

const ADMIN_TOKEN: &str = "workspace-relay-admin-test";

async fn call_json(
    app: &axum::Router,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("Authorization", format!("Bearer {token}"));
    let body = match body {
        Some(val) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&val).unwrap())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn workspace_file_rejects_traversal_before_hub_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let state =
        opencoder_control::new_state(dir.path().join("work"), dir.path().join("data"), None)
            .await
            .unwrap();
    let app = opencoder_control::build_app(state, Some(ADMIN_TOKEN.into()), false);

    for bad in ["", "../secret.txt", "/etc/passwd", ".git/config"] {
        let uri = format!("/api/workspace/file?node_id=n1&path={bad}");
        let (status, body) = call_json(&app, ADMIN_TOKEN, "GET", &uri, None).await;
        assert_eq!(status, 400, "bad={bad} body={body}");
    }
}

#[tokio::test]
async fn workspace_routes_report_503_when_no_online_node_exists() {
    let dir = tempfile::tempdir().unwrap();
    let state =
        opencoder_control::new_state(dir.path().join("work"), dir.path().join("data"), None)
            .await
            .unwrap();
    let app = opencoder_control::build_app(state, Some(ADMIN_TOKEN.into()), false);

    let (st_list, _) = call_json(&app, ADMIN_TOKEN, "GET", "/api/workspace/files", None).await;
    assert_eq!(st_list, 503);
    let (st_file, _) = call_json(
        &app,
        ADMIN_TOKEN,
        "GET",
        "/api/workspace/file?path=README.md",
        None,
    )
    .await;
    assert_eq!(st_file, 503);
}

#[tokio::test]
async fn workspace_routes_enforce_read_only_rbac_for_viewer_and_editor() {
    let dir = tempfile::tempdir().unwrap();
    let state =
        opencoder_control::new_state(dir.path().join("work"), dir.path().join("data"), None)
            .await
            .unwrap();
    let app = opencoder_control::build_app(state, Some(ADMIN_TOKEN.into()), false);

    for (user, role) in [("ws-viewer", "viewer"), ("ws-editor", "editor")] {
        let (st_u, body_u) = call_json(
            &app,
            ADMIN_TOKEN,
            "POST",
            "/api/users",
            Some(json!({"name": user, "role": role})),
        )
        .await;
        assert_eq!(st_u, 200, "{body_u}");

        let (st_t, body_t) = call_json(
            &app,
            ADMIN_TOKEN,
            "POST",
            "/api/tokens",
            Some(json!({"user_name": user, "name": "ws-tok"})),
        )
        .await;
        assert_eq!(st_t, 200, "{body_t}");
        let tok = body_t["token"].as_str().unwrap();

        // Read routes reach relay (503 since no node is connected, never 403).
        let (st_get, _) = call_json(&app, tok, "GET", "/api/workspace/files", None).await;
        assert_eq!(st_get, 503, "{role} GET /api/workspace/files");
        // Mutating methods are strictly denied with 403.
        let (st_post, _) = call_json(
            &app,
            tok,
            "POST",
            "/api/workspace/file",
            Some(json!({})),
        )
        .await;
        assert_eq!(st_post, 403, "{role} POST /api/workspace/file");
    }
}

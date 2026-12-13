//! Server-mode `/api/config` & `/api/config/envs` node-relay contract tests:
//! validates scope preflight (400), missing/offline node handling (503), and
//! role_gate enforcement (Viewer/Editor denied with 403, Admin admitted).
use axum::{body::Body, http::Request};
use serde_json::{json, Value};
use tower::ServiceExt;

const ADMIN_TOKEN: &str = "config-relay-admin-test";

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
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn patch_config_rejects_invalid_scope_before_hub_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let state =
        opencoder_control::new_state(dir.path().join("work"), dir.path().join("data"), None)
            .await
            .unwrap();
    let app = opencoder_control::build_app(state, Some(ADMIN_TOKEN.into()), false);

    let (status, body) = call_json(
        &app,
        ADMIN_TOKEN,
        "PATCH",
        "/api/config?node_id=n1&scope=invalid",
        Some(json!({"modes": {"act": {"max_tokens": 1024}}})),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert!(body["error"]
        .as_str()
        .unwrap_or("")
        .contains("invalid scope"));
}

#[tokio::test]
async fn config_and_envs_routes_report_503_when_no_online_node_exists() {
    let dir = tempfile::tempdir().unwrap();
    let state =
        opencoder_control::new_state(dir.path().join("work"), dir.path().join("data"), None)
            .await
            .unwrap();
    let app = opencoder_control::build_app(state, Some(ADMIN_TOKEN.into()), false);

    let (st_cfg, _) = call_json(&app, ADMIN_TOKEN, "GET", "/api/config", None).await;
    assert_eq!(st_cfg, 503);

    let (st_envs, _) = call_json(&app, ADMIN_TOKEN, "GET", "/api/config/envs", None).await;
    assert_eq!(st_envs, 503);

    let (st_patch, _) = call_json(
        &app,
        ADMIN_TOKEN,
        "PATCH",
        "/api/config?scope=repo",
        Some(json!({"modes": {"act": {"max_tokens": 2048}}})),
    )
    .await;
    assert_eq!(st_patch, 503);
}

#[tokio::test]
async fn config_and_envs_routes_enforce_admin_role_gate() {
    let dir = tempfile::tempdir().unwrap();
    let state =
        opencoder_control::new_state(dir.path().join("work"), dir.path().join("data"), None)
            .await
            .unwrap();
    let app = opencoder_control::build_app(state, Some(ADMIN_TOKEN.into()), false);

    for (user, role) in [("alice-viewer", "viewer"), ("bob-editor", "editor")] {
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
            Some(json!({"user_name": user, "name": "test"})),
        )
        .await;
        assert_eq!(st_t, 200, "{body_t}");
        let tok = body_t["token"].as_str().unwrap();

        for (method, path, payload) in [
            ("GET", "/api/config", None),
            ("GET", "/api/config/envs", None),
            (
                "PATCH",
                "/api/config?scope=repo",
                Some(json!({"modes": {"act": {"max_tokens": 1024}}})),
            ),
        ] {
            let (status, body) = call_json(&app, tok, method, path, payload).await;
            assert_eq!(status, 403, "{role} {method} {path}: {body}");
        }
    }
}

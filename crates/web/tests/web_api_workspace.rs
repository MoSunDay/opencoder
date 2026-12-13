//! Security and functional tests for read-only `/api/workspace/files` and
//! `/api/workspace/file` endpoints: ignored dirs, query/limit filtering,
//! UTF-8 truncation, `..` traversal rejection, and symlink escape rejection.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::Router;
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_store::{Store, TursoStore};
use serde_json::Value;
use tower::ServiceExt;

fn app(state: Arc<opencoder_web::AppState>) -> Router {
    Router::new()
        .route(
            "/api/workspace/files",
            get(opencoder_web::api_workspace::list_files),
        )
        .route(
            "/api/workspace/file",
            get(opencoder_web::api_workspace::read_file),
        )
        .with_state(state)
}

async fn state(workdir: &Path) -> Arc<opencoder_web::AppState> {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    Arc::new(opencoder_web::AppState {
        config_home: None,
        client_override: Some(Arc::new(MockChatClient::new()) as Arc<dyn ChatStream>),
        brain: opencoder_web::api_brain::mock_brain(store.clone()),
        store,
        workdir: workdir.to_path_buf(),
        handles: opencoder_web::handle::new_handle_map(),
        nodes: Arc::new(opencoder_web::nodes_state::NodeHub::new()),
        controls: Arc::new(opencoder_web::control_state::ControlHub::new()),
        team: opencoder_web::team_state::mock(),
        project: opencoder_web::ProjectService::new(),
    })
}

async fn get_json(router: &Router, uri: &str) -> (StatusCode, Value) {
    let resp = router
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn lists_workspace_files_skipping_ignored_dirs_and_honoring_query_and_limit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/chat")).unwrap();
    fs::create_dir_all(root.join(".git/objects")).unwrap();
    fs::create_dir_all(root.join("target/debug")).unwrap();
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();

    fs::write(root.join("README.md"), "# hello").unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(root.join("src/chat/panel.jsx"), "export default null;").unwrap();
    fs::write(root.join(".git/config"), "[core]").unwrap();
    fs::write(root.join("target/debug/app"), "bin").unwrap();
    fs::write(root.join("node_modules/pkg/index.js"), "module.exports={}").unwrap();

    let router = app(state(root).await);
    let (status, body) = get_json(&router, "/api/workspace/files").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let files: Vec<String> = body["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        files,
        vec!["README.md", "src/chat/panel.jsx", "src/main.rs"]
    );
    assert_eq!(body["truncated"], false);

    let (status, filtered) = get_json(&router, "/api/workspace/files?q=CHAT").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(filtered["files"], serde_json::json!(["src/chat/panel.jsx"]));

    let (status, limited) = get_json(&router, "/api/workspace/files?limit=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(limited["files"].as_array().unwrap().len(), 2);
    assert_eq!(limited["truncated"], true);
}

#[tokio::test]
async fn reads_regular_file_and_truncates_oversized_utf8_safely() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/plan.md"), "# Plan\n- step 1\n").unwrap();
    let big = "中".repeat(60_000); // 180_000 bytes > 128 KiB
    fs::write(root.join("docs/big.txt"), &big).unwrap();

    let router = app(state(root).await);
    let (status, body) = get_json(&router, "/api/workspace/file?path=docs/plan.md").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["path"], "docs/plan.md");
    assert_eq!(body["content"], "# Plan\n- step 1\n");
    assert_eq!(body["truncated"], false);

    let (status, big_body) = get_json(&router, "/api/workspace/file?path=docs/big.txt").await;
    assert_eq!(status, StatusCode::OK, "{big_body}");
    assert_eq!(big_body["truncated"], true);
    assert!(big_body["content"].as_str().unwrap().starts_with("中中中"));
}

#[tokio::test]
async fn rejects_traversal_absolute_git_and_directory_paths() {
    let outer = tempfile::tempdir().unwrap();
    let workdir = outer.path().join("repo");
    fs::create_dir_all(workdir.join("src")).unwrap();
    fs::create_dir_all(workdir.join(".git")).unwrap();
    fs::write(outer.path().join("secret.txt"), "top-secret").unwrap();
    fs::write(workdir.join(".git/config"), "[core]").unwrap();

    let router = app(state(&workdir).await);
    for bad in [
        "",
        "../secret.txt",
        "src/../../secret.txt",
        "/etc/passwd",
        ".git/config",
        "src",
    ] {
        let uri = format!("/api/workspace/file?path={bad}");
        let (status, body) = get_json(&router, &uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "path={bad} body={body}");
    }

    let (status, _) = get_json(&router, "/api/workspace/file?path=missing.rs").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn rejects_symlink_file_and_directory_escaping_workspace_root() {
    let outer = tempfile::tempdir().unwrap();
    let workdir = outer.path().join("repo");
    let external_dir = outer.path().join("outside");
    fs::create_dir_all(workdir.join("src")).unwrap();
    fs::create_dir_all(&external_dir).unwrap();
    fs::write(external_dir.join("secret.txt"), "outside-secret").unwrap();
    fs::write(workdir.join("src/ok.rs"), "pub fn ok() {}").unwrap();

    // File symlink escaping root
    symlink(external_dir.join("secret.txt"), workdir.join("leak.txt")).unwrap();
    // Directory symlink escaping root
    symlink(&external_dir, workdir.join("escape_dir")).unwrap();
    // Dangling symlink pointing outside root
    symlink(
        external_dir.join("does_not_exist.txt"),
        workdir.join("dangling.txt"),
    )
    .unwrap();

    let router = app(state(&workdir).await);

    // Listing must omit every symlink resolving outside root
    let (status, listed) = get_json(&router, "/api/workspace/files").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["files"], serde_json::json!(["src/ok.rs"]));

    // Direct reads through escaping file symlink, escaping dir symlink, or dangling symlink must return 403
    for escaping in ["leak.txt", "escape_dir/secret.txt", "dangling.txt"] {
        let uri = format!("/api/workspace/file?path={escaping}");
        let (status, body) = get_json(&router, &uri).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "path={escaping} body={body}");
    }
}

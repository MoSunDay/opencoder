//! Scope routing of `PATCH /api/config`: the `?scope=` query selects the
//! repo (default), global or active-Env config destination, and the
//! repo-scoped `project.env` key is refused outside repo scope.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{get, patch};
use axum::Router;
use opencoder_core::ConfigSaveRoute;
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_store::{Store, TursoStore};
use tower::ServiceExt;

fn app(state: Arc<opencoder_web::AppState>) -> Router {
    Router::new()
        .route("/api/config", get(opencoder_web::api_ops::get_config))
        .route("/api/config", patch(opencoder_web::api_ops::patch_config))
        .route(
            "/api/config/envs",
            get(opencoder_web::api_ops::get_config_envs),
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

/// A repo workdir plus a config home that is isolated from it: the workdir
/// owns a `.git` directory (so the repo root is the workdir itself, never a
/// shared tmp ancestor) and every global path resolves under `home`.
struct Fixture {
    workdir: tempfile::TempDir,
    home: tempfile::TempDir,
    _iso: opencoder_core::ScopedConfigHome,
    state: Arc<opencoder_web::AppState>,
}

async fn fixture() -> Fixture {
    let workdir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(workdir.path().join(".git")).unwrap();
    let iso = opencoder_core::scoped_config_home(home.path().to_path_buf());
    let state = state(workdir.path()).await;
    Fixture {
        workdir,
        home,
        _iso: iso,
        state,
    }
}

impl Fixture {
    fn repo_config(&self) -> PathBuf {
        self.workdir.path().join(".opencoder").join("config.json")
    }

    fn global_config(&self) -> PathBuf {
        self.home.path().join(".opencoder").join("config.json")
    }

    fn env_config(&self, name: &str) -> PathBuf {
        self.home
            .path()
            .join(".opencoder")
            .join("envs")
            .join(name)
            .join("config.json")
    }

    /// Paths a repo-scope save may create; all must stay missing when the
    /// patch is routed elsewhere.
    fn project_files(&self) -> [PathBuf; 2] {
        [
            self.repo_config(),
            self.workdir.path().join("opencoder.json"),
        ]
    }
}

/// PATCH `/api/config?<query>` (no query when empty) and return the status
/// plus the decoded JSON body.
async fn patch_request(app: &Router, query: &str, body: &str) -> (StatusCode, serde_json::Value) {
    let uri = if query.is_empty() {
        "/api/config".to_string()
    } else {
        format!("/api/config?{query}")
    };
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn assert_no_project_files(fx: &Fixture, context: &str) {
    for path in fx.project_files() {
        assert!(
            !path.exists(),
            "{context}: {} must not exist",
            path.display()
        );
    }
}

#[test]
fn config_save_route_maps_scope_names_onto_core_save_routes() {
    use opencoder_web::api_ops::config_save_route;
    assert_eq!(config_save_route(None), Ok(ConfigSaveRoute::Auto));
    assert_eq!(config_save_route(Some("repo")), Ok(ConfigSaveRoute::Auto));
    assert_eq!(
        config_save_route(Some("global")),
        Ok(ConfigSaveRoute::Global)
    );
    assert_eq!(
        config_save_route(Some("env")),
        Ok(ConfigSaveRoute::EnvAware)
    );
    for bogus in ["bogus", "", "REPO", "repo "] {
        let err = config_save_route(Some(bogus)).unwrap_err();
        assert!(err.contains(&format!("invalid scope `{bogus}`")), "{err}");
        assert!(err.contains("expected repo, global or env"), "{err}");
    }
}

#[tokio::test]
async fn patch_config_default_scope_writes_repo_config_not_global() {
    let fx = fixture().await;
    let app = app(fx.state.clone());
    let (status, body) = patch_request(&app, "", r#"{"model":"openai/scope-test"}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(read_json(&fx.repo_config())["model"], "openai/scope-test");
    assert!(
        !fx.global_config().exists(),
        "the default scope must never write the global config"
    );
}

#[tokio::test]
async fn patch_config_scope_repo_writes_repo_env_selection() {
    let fx = fixture().await;
    opencoder_core::create_config_env("alpha").unwrap();
    let app = app(fx.state.clone());
    let (status, body) = patch_request(&app, "scope=repo", r#"{"project":{"env":"alpha"}}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(read_json(&fx.repo_config())["project"]["env"], "alpha");
    let env = opencoder_core::config_env_status_for(fx.workdir.path()).unwrap();
    assert_eq!(env.active.as_deref(), Some("alpha"));
    assert!(!fx.global_config().exists());
    assert!(
        !fx.home
            .path()
            .join(".opencoder")
            .join("active_env")
            .exists(),
        "a repo selection must not touch the global marker"
    );
}

#[tokio::test]
async fn patch_config_scope_env_without_active_env_falls_back_to_repo() {
    let fx = fixture().await;
    // The Env exists but nothing selects it: no marker, no repo selection.
    opencoder_core::create_config_env("alpha").unwrap();
    let app = app(fx.state.clone());
    let (status, body) =
        patch_request(&app, "scope=env", r#"{"model":"openai/env-fallback"}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(read_json(&fx.repo_config())["model"], "openai/env-fallback");
    assert!(read_json(&fx.env_config("alpha"))["model"].is_null());
    assert!(!fx.global_config().exists());

    // With no Env resolving as active, `env` behaves like `repo`, so the
    // repo-scoped key is accepted on that route too -- and once stored it
    // becomes the workdir's selection.
    let (status, body) = patch_request(&app, "scope=env", r#"{"project":{"env":"alpha"}}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(read_json(&fx.repo_config())["project"]["env"], "alpha");
    let env = opencoder_core::config_env_status_for(fx.workdir.path()).unwrap();
    assert_eq!(env.active.as_deref(), Some("alpha"));
}

#[tokio::test]
async fn patch_config_scope_global_writes_global_and_rejects_repo_env_key() {
    let fx = fixture().await;
    opencoder_core::create_config_env("alpha").unwrap();
    let app = app(fx.state.clone());
    let (status, body) =
        patch_request(&app, "scope=global", r#"{"model":"openai/global-test"}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        read_json(&fx.global_config())["model"],
        "openai/global-test"
    );
    assert_no_project_files(&fx, "scope=global must not write the repo");

    let (status, body) =
        patch_request(&app, "scope=global", r#"{"project":{"env":"alpha"}}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["ok"].is_boolean() && body["ok"] == false, "{body}");
    let err = body["error"].as_str().unwrap_or_default();
    assert!(err.contains("project.env"), "{body}");
    assert!(err.contains("scope=repo"), "{body}");
    // Refused before any write: the global file keeps its model and gains
    // no `project` section.
    let global = read_json(&fx.global_config());
    assert_eq!(global["model"], "openai/global-test");
    assert!(global.get("project").is_none(), "{global}");
    assert_no_project_files(&fx, "a refused patch must not write the repo");
}

#[tokio::test]
async fn patch_config_scope_env_routes_to_active_env_and_rejects_repo_env_key() {
    let fx = fixture().await;
    opencoder_core::create_config_env("alpha").unwrap();
    opencoder_core::activate_config_env("alpha").unwrap();
    let app = app(fx.state.clone());
    let (status, body) = patch_request(&app, "scope=env", r#"{"model":"openai/env-test"}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        read_json(&fx.env_config("alpha"))["model"],
        "openai/env-test"
    );
    assert_no_project_files(&fx, "scope=env must not write the repo");
    assert!(!fx.global_config().exists());

    let (status, body) = patch_request(&app, "scope=env", r#"{"project":{"env":"alpha"}}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let err = body["error"].as_str().unwrap_or_default();
    assert!(err.contains("project.env"), "{body}");
    assert!(err.contains("scope=repo"), "{body}");
    let env = read_json(&fx.env_config("alpha"));
    assert_eq!(env["model"], "openai/env-test");
    assert!(env.get("project").is_none(), "{env}");
}

#[tokio::test]
async fn patch_config_invalid_scope_returns_400() {
    let fx = fixture().await;
    let app = app(fx.state.clone());
    let (status, body) =
        patch_request(&app, "scope=bogus", r#"{"model":"openai/never-written"}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let err = body["error"].as_str().unwrap_or_default();
    assert!(err.contains("invalid scope"), "{body}");
    assert!(err.contains("bogus"), "{body}");
    assert_no_project_files(&fx, "an invalid scope must not write the repo");
    assert!(!fx.global_config().exists());
}

#[tokio::test]
async fn get_config_envs_reports_available_envs_and_repo_selection() {
    let fx = fixture().await;
    let app = app(fx.state.clone());
    opencoder_core::create_config_env("dev").unwrap();
    opencoder_core::create_config_env("prod").unwrap();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/config/envs")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let initial: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(initial["source"], serde_json::json!("none"));
    assert!(initial["active"].is_null());
    assert_eq!(initial["envs"].as_array().unwrap().len(), 2);

    let (status, _) = patch_request(&app, "scope=repo", r#"{"project":{"env":"prod"}}"#).await;
    assert_eq!(status, StatusCode::OK);

    let resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/config/envs")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let bytes2 = axum::body::to_bytes(resp2.into_body(), 1 << 20)
        .await
        .unwrap();
    let switched: serde_json::Value = serde_json::from_slice(&bytes2).unwrap();
    assert_eq!(switched["source"], serde_json::json!("repo"));
    assert_eq!(switched["active"], serde_json::json!("prod"));
    assert_eq!(switched["repo_env"], serde_json::json!("prod"));
}

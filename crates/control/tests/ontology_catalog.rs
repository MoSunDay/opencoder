use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router,
};
use opencoder_core::{
    identity::{Identity, Role},
    ontology::platform_for_path,
};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tower::ServiceExt;

#[path = "ontology_catalog/release.rs"]
mod release;

struct Fixture {
    root: tempfile::TempDir,
    state: Arc<opencoder_control::AppState>,
    app: Router,
}
impl Fixture {
    async fn new() -> Self {
        Self::with_background(true).await
    }
    async fn with_background(enabled: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        std::fs::create_dir(&work).unwrap();
        std::fs::create_dir(root.path().join("agents")).unwrap();
        std::fs::create_dir_all(root.path().join("share/todo")).unwrap();
        std::fs::write(
            work.join("opencoder.json"),
            json!({"agent":{
                "agents_dir":root.path().join("agents"),"share_dir":root.path().join("share")
            }})
            .to_string(),
        )
        .unwrap();
        let state = opencoder_control::new_state(work, root.path().join("data"), None)
            .await
            .unwrap();
        state
            .lifecycle
            .catalog_started
            .store(!enabled, std::sync::atomic::Ordering::SeqCst);
        let app = opencoder_control::build_app(state.clone(), None, false);
        Self { root, state, app }
    }
    async fn call(&self, role: Role, method: &str, path: &str, value: Value) -> (u16, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(Body::from(value.to_string()))
            .unwrap();
        request.extensions_mut().insert(Identity {
            name: "catalog-test".into(),
            role,
        });
        let response = self.app.clone().oneshot(request).await.unwrap();
        let code = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), 8 * 1024 * 1024)
            .await
            .unwrap();
        (
            code,
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| json!({"text":String::from_utf8_lossy(&bytes)})),
        )
    }
    async fn ok(&self, method: &str, path: &str, value: Value) -> Value {
        let (code, result) = self.call(Role::Admin, method, path, value).await;
        assert!(
            (200..300).contains(&code),
            "{method} {path}: {code} {result}"
        );
        result
    }
    async fn list(&self) -> Value {
        self.ok(
            "GET",
            "/api/ontology/envs/debug/capabilities?limit=500",
            Value::Null,
        )
        .await
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.state.lifecycle.retire();
    }
}

#[tokio::test]
async fn native_changes_automatically_update_catalog_and_keep_read_permissions() {
    let f = Fixture::new().await;
    let sync = "/api/ontology/envs/debug/sync";
    f.ok("POST", sync, Value::Null).await;
    let initial = f.list().await;
    assert!(initial["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["capability"]["key"] == "platform:project"));
    assert!(initial["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["capability"]["kind"] == "operator"));
    f.ok(
        "POST",
        "/api/teams",
        json!({"name":"catalog-team","captain":"act","members":[{"agent":"act"}]}),
    )
    .await;
    let item = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let list = f.list().await;
            if let Some(item) = list["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["capability"]["source_id"] == "team-catalog-team")
            {
                break item.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("successful native write must trigger synchronization");
    assert!(item["capability"]["dependencies"]
        .as_array()
        .unwrap()
        .contains(&json!("native:builtin-agent-act")));
    assert_eq!(f.call(Role::Viewer, "GET", sync, Value::Null).await.0, 200);
    assert_eq!(f.call(Role::Viewer, "POST", sync, Value::Null).await.0, 403);
    assert_eq!(
        f.call(Role::Viewer, "GET", &format!("{sync}/check"), Value::Null)
            .await
            .0,
        200
    );
    let detail = f
        .ok(
            "GET",
            &format!(
                "/api/ontology/envs/debug/entities/{}",
                item["id"].as_str().unwrap()
            ),
            Value::Null,
        )
        .await;
    assert_eq!(detail["management"]["managed_by"], "platform-catalog");
    let filtered = f
        .ok(
            "GET",
            "/api/ontology/envs/debug/capabilities?kind=team&query=catalog-team&limit=1",
            Value::Null,
        )
        .await;
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["items"][0]["id"], item["id"]);
}

#[tokio::test]
async fn platform_tui_entry_synchronizes_interactive_env_and_mode_model_configuration() {
    let f = Fixture::with_background(false).await;
    let sync = "/api/ontology/envs/debug/sync";
    f.ok("POST", sync, Value::Null).await;
    let listed = f.list().await;
    let row = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["capability"]["key"] == "platform:tui")
        .expect("the existing TUI capability must be synchronized");
    let capability = &row["capability"];
    assert_eq!(capability["name"], "终端交互与配置");
    let description = capability["description"].as_str().unwrap();
    for text in [
        "/env",
        "/env global",
        "/envs",
        "/model",
        "/config",
        "/cli",
        "/skill",
        "/model、/config 均仅提供 Act/Plan 两个 scope",
        "Shared 是配置文件中的继承基值",
        "/model 提供模型选择",
        "两行始终显示有效值",
        "Shared 会话选择立即生效",
        "优先于 modes.shared.model",
        "{} 或缺省字段表示继承配置",
        "整体 NULL 保留 legacy 语义",
        "Provider 新增、编辑、删除",
        "session-only",
        "/config 配置 Act/Plan 生成参数",
        "两个菜单都可在任务运行中打开",
        "都在当前 LLM 请求结束后、下一次请求前生效",
        "进行中的请求沿用旧配置",
        "UI 立即提交显示",
        "/model 落盘保存",
        "/env 切换与 session-only 的 Provider 增删仍需空闲",
        "EnvAware",
        "legacy Auto",
        "Resume/Fork",
        "外层 config/client/chat",
        "失败保留原运行时",
    ] {
        assert!(description.contains(text), "missing {text}: {description}");
    }
    assert_eq!(
        capability["cli"],
        json!([
            "TUI /env",
            "TUI /envs",
            "TUI /model",
            "TUI /config",
            "TUI /cli",
            "TUI /skill",
            "TUI /bg",
            "opencoder-cli raw call METHOD PATH"
        ])
    );
    assert_eq!(capability["api"], json!(["/api/tui", "/api/config"]));

    let (status, check) = f
        .call(Role::Viewer, "GET", &format!("{sync}/check"), Value::Null)
        .await;
    assert_eq!(status, 200, "{check}");
    assert_eq!(check["in_sync"], true, "{check}");
}

/// The reworded `storage` entry reaches the synchronized catalog: the
/// read-only default, the explicit `--writable` opt-in and the
/// stopped-writers TRUNCATE checkpoint are all queryable, and the sync check
/// reports no drift between the platform source and the stored documents.
#[tokio::test]
async fn platform_storage_entry_synchronizes_read_only_default_and_checkpoint_gate() {
    let f = Fixture::with_background(false).await;
    let sync = "/api/ontology/envs/debug/sync";
    f.ok("POST", sync, Value::Null).await;
    let listed = f.list().await;
    let row = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["capability"]["key"] == "platform:storage")
        .expect("the storage capability must be synchronized");
    let capability = &row["capability"];
    assert_eq!(capability["source_id"], "storage");
    assert_eq!(capability["name"], "本地数据库工具");
    let description = capability["description"].as_str().unwrap();
    for text in [
        "serve 默认只读",
        "--writable",
        "与 --read-only 互斥",
        "写者锁",
        "query 为只读查询",
        "backup 复制一致快照",
        "checkpoint 执行 TRUNCATE 检查点",
        "--writers-stopped",
    ] {
        assert!(description.contains(text), "missing {text}: {description}");
    }
    assert_eq!(capability["cli"], json!(["opencoder-cli storage --help"]));
    assert_eq!(capability["api"], json!([]));

    let (status, check) = f
        .call(Role::Viewer, "GET", &format!("{sync}/check"), Value::Null)
        .await;
    assert_eq!(status, 200, "{check}");
    assert_eq!(check["in_sync"], true, "{check}");
}

#[tokio::test]
async fn capability_detail_returns_the_listed_document() {
    let f = Fixture::new().await;
    f.ok("POST", "/api/ontology/envs/debug/sync", Value::Null)
        .await;
    let listed = f.list().await;
    let row = listed["items"]
        .as_array()
        .expect("synced catalog must list capabilities")
        .first()
        .expect("at least one capability")
        .clone();
    let id = row["id"].as_str().unwrap().to_owned();
    let detail = f
        .ok(
            "GET",
            &format!("/api/ontology/envs/debug/capabilities/{id}"),
            Value::Null,
        )
        .await;
    // The detail document wraps the very row the list serves.
    assert_eq!(detail["item"], row);
    assert_eq!(
        detail["item"]["capability"]["kind"],
        row["capability"]["kind"]
    );

    // Unknown but well-formed id: the store misses and the handler maps it to
    // the not-found error contract.
    let (code, body) = f
        .call(
            Role::Admin,
            "GET",
            "/api/ontology/envs/debug/capabilities/00000000-0000-0000-0000-000000000000",
            Value::Null,
        )
        .await;
    assert_eq!(code, 404, "{body}");
    assert_eq!(body["code"], "not_found");
    // Pinned: only UUID-shaped ids are addressable; anything else is rejected
    // as an invalid request instead of a lookup miss.
    let (code, body) = f
        .call(
            Role::Admin,
            "GET",
            "/api/ontology/envs/debug/capabilities/does-not-exist",
            Value::Null,
        )
        .await;
    assert_eq!(code, 422, "{body}");
    assert_eq!(body["code"], "invalid_request");
}

#[tokio::test]
async fn source_failure_keeps_previous_snapshot_and_recovers_after_restart() {
    let f = Fixture::new().await;
    f.ok("POST","/api/dag/defs",json!({"name":"catalog-dag","steps":[{"name":"run","kind":{"type":"binary","resource":"tool@v1"}}]})).await;
    f.ok("POST", "/api/ontology/envs/debug/sync", Value::Null)
        .await;
    let before = f.list().await;
    let agents = f.root.path().join("agents");
    std::fs::remove_dir(&agents).unwrap();
    std::fs::write(&agents, "invalid source directory").unwrap();
    let failed = f
        .call(
            Role::Admin,
            "POST",
            "/api/ontology/envs/debug/sync",
            Value::Null,
        )
        .await;
    assert_eq!(failed.0, 502, "{}", failed.1);
    assert_eq!(f.list().await, before);
    let status = f
        .ok("GET", "/api/ontology/envs/debug/sync", Value::Null)
        .await;
    assert_eq!(status["state"], "error");
    assert!(status["last_success"].is_string());
    std::fs::remove_file(&agents).unwrap();
    std::fs::create_dir(&agents).unwrap();
    f.state.lifecycle.retire();
    f.state.lifecycle.drained().await;
    let reopened =
        opencoder_control::new_state(f.state.workdir.clone(), f.root.path().join("data"), None)
            .await
            .unwrap();
    let app = opencoder_control::build_app(reopened.clone(), None, false);
    let recovered = Fixture {
        root: tempfile::tempdir().unwrap(),
        state: reopened,
        app,
    };
    recovered
        .ok("POST", "/api/ontology/envs/debug/sync", Value::Null)
        .await;
    assert_eq!(recovered.list().await, before);
    recovered
        .ok("DELETE", "/api/dag/defs/catalog-dag", Value::Null)
        .await;
    recovered
        .ok("POST", "/api/ontology/envs/debug/sync", Value::Null)
        .await;
    assert!(!recovered.list().await["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["capability"]["source_id"] == "dag-catalog-dag"));
}

#[tokio::test]
async fn concurrent_syncs_are_serialized_and_retired_servers_do_not_start_more() {
    let f = Fixture::new().await;
    let path = "/api/ontology/envs/debug/sync";
    let (a, b) = tokio::join!(
        f.ok("POST", path, Value::Null),
        f.ok("POST", path, Value::Null)
    );
    assert_eq!(a["state"], "ready");
    assert_eq!(b["state"], "ready");
    let entries = f.list().await;
    let ids: std::collections::BTreeSet<_> = entries["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), entries["total"].as_u64().unwrap() as usize);
    f.state.lifecycle.retire();
    f.state.lifecycle.drained().await;
    assert_eq!(f.call(Role::Admin, "POST", path, Value::Null).await.0, 502);
}

#[tokio::test]
async fn forwarded_resource_changes_notify_sync_only_after_success() {
    let f = Fixture::with_background(false).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let resource_service = format!("http://{}", listener.local_addr().unwrap());
    let owner = Router::new().route(
        "/api/agents/nfs",
        axum::routing::post(|axum::Json(value): axum::Json<Value>| async move {
            let status = if value["enabled"] == true {
                axum::http::StatusCode::SERVICE_UNAVAILABLE
            } else {
                axum::http::StatusCode::OK
            };
            (status, axum::Json(json!({"enabled":false})))
        }),
    );
    let task = tokio::spawn(async move { axum::serve(listener, owner).await.unwrap() });
    f.state
        .lifecycle
        .platform
        .set(opencoder_core::fleet::release::PlatformConfig {
            release_id: "fixture".into(),
            state_dir: f.root.path().into(),
            host_service: resource_service.clone(),
            resource_service,
        })
        .unwrap();
    f.state.lifecycle.credential.set("fixture".into()).unwrap();
    f.ok("POST", "/api/agents/nfs", json!({"enabled":false}))
        .await;
    tokio::time::timeout(
        Duration::from_secs(1),
        f.state.lifecycle.catalog_changed.notified(),
    )
    .await
    .expect("forwarded success must notify the same background synchronizer");
    assert_eq!(
        f.call(
            Role::Admin,
            "POST",
            "/api/agents/nfs",
            json!({"enabled":true})
        )
        .await
        .0,
        503
    );
    assert!(tokio::time::timeout(
        Duration::from_millis(20),
        f.state.lifecycle.catalog_changed.notified(),
    )
    .await
    .is_err());
    task.abort();
}

#[tokio::test]
async fn platform_project_entry_synchronizes_ontology_changes_and_conflicts() {
    let f = Fixture::new().await;
    f.ok("POST", "/api/ontology/envs/debug/sync", Value::Null)
        .await;
    let check = f
        .ok("GET", "/api/ontology/envs/debug/sync/check", Value::Null)
        .await;
    assert_eq!(check["in_sync"], true, "{check}");
    let entries = f.list().await;
    let project = entries["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["capability"]["key"] == "platform:project")
        .expect("platform:project entry exists");
    assert!(
        project["capability"]["description"]
            .as_str()
            .unwrap()
            .contains("Ontology 实体与关系变更追踪和冲突检查"),
        "{project}"
    );
}

#[test]
fn public_control_routes_have_platform_catalog_ownership() {
    fn visit(path: &std::path::Path, count: &mut usize) {
        for item in std::fs::read_dir(path).unwrap() {
            let path = item.unwrap().path();
            if path.is_dir() {
                visit(&path, count);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                for route in source.split(".route(").skip(1) {
                    let route = route.trim_start();
                    if !route.starts_with('"') {
                        continue;
                    }
                    let Some(route) = route.split('"').nth(1) else {
                        continue;
                    };
                    if !route.starts_with("/api/") && route != "/metrics" {
                        continue;
                    }
                    assert!(
                        platform_for_path(route).is_some(),
                        "unregistered route {route} in {}",
                        path.display()
                    );
                    *count += 1;
                }
            }
        }
    }
    let mut count = 0;
    visit(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut count,
    );
    assert!(count > 100);
}

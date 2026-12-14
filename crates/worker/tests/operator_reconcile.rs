//! Real Linux integration test for node startup Operator reconciliation, drift
//! reporting & fail-closed dispatch blocking, and safe legacy `ocop-*` sweep (02-4).
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{ExecutionKind, ExecutionRef, NodeOperation, RpcReply};
use opencoder_llm::{LlmEvent, MockChatClient};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity::{self as identity, persistent_user};
use opencoder_worker::{DirectoryLayout, Worker, WorkerOptions};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

fn root_only() -> bool {
    let ok = unsafe { libc::geteuid() } == 0;
    if !ok {
        eprintln!("skipping: operator reconciliation tests require root");
    }
    ok
}

fn unique_user(tag: &str) -> String {
    let suffix = ulid::Ulid::new().to_string().to_ascii_lowercase();
    format!("op-{tag}-{}", &suffix[suffix.len() - 8..])
}

struct UserCleanup {
    username: String,
    home: PathBuf,
}

impl UserCleanup {
    fn new(username: impl Into<String>) -> Self {
        let username = username.into();
        let home = PathBuf::from(format!("/home/{username}"));
        Self { username, home }
    }
}

impl Drop for UserCleanup {
    fn drop(&mut self) {
        if let Some(entry) = persistent_user::os::passwd_entry(&self.username) {
            let _ = persistent_user::os::terminate_uid_processes(entry.uid);
        }
        let _ = std::process::Command::new("userdel")
            .args(["-r", &self.username])
            .output();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

struct EphemeralGuard(String);
impl Drop for EphemeralGuard {
    fn drop(&mut self) {
        let _ = std::process::Command::new("userdel").arg(&self.0).output();
    }
}

async fn api_call(app: &axum::Router, method: &str, path: &str, body: Value) -> RpcReply {
    let payload = if body.is_null() {
        String::new()
    } else {
        serde_json::to_string(&body).unwrap()
    };
    let req = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(payload))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    RpcReply { status, body }
}

async fn wait_node_ready(app: &axum::Router, node_id: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let res = api_call(app, "GET", "/api/nodes", Value::Null).await;
            if res.body["nodes"].as_array().is_some_and(|rows| {
                rows.iter().any(|r| {
                    r["id"] == node_id && r["online"] == true && r["snapshot"]["ready"] == true
                })
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("node ready");
}

#[tokio::test]
async fn node_restart_sweeps_stale_ephemeral_and_flags_drifted_operator_fail_closed() {
    if !root_only() {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let _config_scope = opencoder_core::config::scoped_config_home(dir.path().join("config-home"));
    let global_cfg = opencoder_core::Config::global_config_path().unwrap();
    std::fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    std::fs::write(&global_cfg, r#"{"context_limit":1000000}"#).unwrap();

    let client = Arc::new(
        MockChatClient::new().with_default(vec![LlmEvent::Completed {
            text: "healthy answer".into(),
            tool_calls: vec![],
            usage: None,
        }]),
    );
    let state = opencoder_control::new_state(
        dir.path().join("server-work"),
        dir.path().join("server"),
        Some(client.clone()),
    )
    .await
    .unwrap();
    let app = opencoder_control::build_app(state.clone(), None, false);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server_app = app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, server_app).await.unwrap() });

    let node_workdir = dir.path().join("node04-work");
    let node_data = dir.path().join("node04-data");
    std::fs::create_dir_all(node_workdir.join(".opencoder")).unwrap();

    // --- Boot #1 ---
    let node1 = Worker::open(
        WorkerOptions {
            name: "node04".into(),
            workdir: node_workdir.clone(),
            data_dir: node_data.clone(),
            workflow_root: None,
            max_runs: Some(4),
            dag: false,
        },
        Some(client.clone()),
    )
    .await
    .unwrap();
    let node_id = node1.registration().id;
    let service1: Arc<dyn NodeService> = Arc::new(node1.clone());
    let url1 = url.clone();
    let chan1 =
        tokio::spawn(async move { opencoder_node::fleet::run(&url1, "test", service1).await });
    wait_node_ready(&app, &node_id).await;

    let good_user = unique_user("good");
    let drift_user = unique_user("drft");
    let _good_guard = UserCleanup::new(&good_user);
    let _drift_guard = UserCleanup::new(&drift_user);

    let good_op = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({"name": good_user, "linux_username": good_user, "egress_policy": {"mode": "deny_all"}}),
    )
    .await;
    assert_eq!(good_op.status, 200, "{good_op:?}");
    let good_id = good_op.body["id"].as_str().unwrap().to_owned();

    let drift_op = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({"name": drift_user, "linux_username": drift_user, "egress_policy": {"mode": "deny_all"}}),
    )
    .await;
    assert_eq!(drift_op.status, 200, "{drift_op:?}");
    let drift_id = drift_op.body["id"].as_str().unwrap().to_owned();

    // Provision a stale legacy ephemeral `ocop-operator-*` account whose execution is terminal.
    let stale_exec_id = format!("operator-{}", ulid::Ulid::new());
    let stale_ephemeral_user = identity::username_for(&stale_exec_id).unwrap();
    let _eph_guard = EphemeralGuard(stale_ephemeral_user.clone());
    let layout = DirectoryLayout::new(node_data.clone(), None).unwrap();
    let stale_home = layout
        .home_dir(ExecutionKind::Operator, &stale_exec_id)
        .unwrap();
    std::fs::create_dir_all(&stale_home).unwrap();
    let _ = identity::provision(&stale_home, &stale_exec_id, &[]).unwrap();
    // Simulate an orphaned stale legacy `ocop-*` whose execution directory was already removed.
    std::fs::remove_dir_all(
        layout
            .execution_dir(ExecutionKind::Operator, &stale_exec_id)
            .unwrap(),
    )
    .unwrap();
    assert!(identity::lookup(&stale_ephemeral_user).is_some());

    // Stop Boot #1 cleanly (release node data lock + disconnect socket).
    chan1.abort();
    node1.shutdown().await.unwrap();
    drop(node1);

    // Wait until control plane observes disconnect before reconnecting Boot #2.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let res = api_call(&app, "GET", "/api/nodes", Value::Null).await;
            let online = res.body["nodes"]
                .as_array()
                .and_then(|rows| rows.iter().find(|r| r["id"] == node_id))
                .and_then(|r| r["online"].as_bool())
                .unwrap_or(false);
            if !online {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("node1 disconnected");

    // Introduce host drift while node is down: remove `/home/<drift_user>`!
    let drift_home = PathBuf::from(format!("/home/{drift_user}"));
    std::fs::remove_dir_all(&drift_home).unwrap();
    assert!(!drift_home.exists());

    // --- Boot #2 (node restart on same data_dir) ---
    let node2 = Worker::open(
        WorkerOptions {
            name: "node04".into(),
            workdir: node_workdir,
            data_dir: node_data,
            workflow_root: None,
            max_runs: Some(4),
            dag: false,
        },
        Some(client),
    )
    .await
    .unwrap();

    // 1. Stale legacy ephemeral `ocop-*` was swept; persistent `good_user` was untouched.
    assert!(
        identity::lookup(&stale_ephemeral_user).is_none(),
        "stale legacy ephemeral account {stale_ephemeral_user} must be swept on startup"
    );
    assert!(
        persistent_user::os::passwd_entry(&good_user).is_some(),
        "persistent operator {good_user} must never be swept"
    );
    assert!(Path::new(&format!("/home/{good_user}")).is_dir());

    // 2. Node snapshot immediately marks `good_user` healthy and `drift_user` unhealthy.
    let snap2 = node2.snapshot();
    let good_snap = snap2
        .operators
        .iter()
        .find(|o| o.id == good_id)
        .expect("good op in snapshot");
    assert!(good_snap.health_error.is_none(), "{good_snap:?}");
    let drift_snap = snap2
        .operators
        .iter()
        .find(|o| o.id == drift_id)
        .expect("drift op in snapshot");
    assert!(
        drift_snap
            .health_error
            .as_deref()
            .is_some_and(|e| e.contains("home directory") && e.contains("missing")),
        "expected missing home dir health_error, got: {drift_snap:?}"
    );

    // 3. Reconnect to control plane & verify control plane syncs health drift and blocks dispatch.
    let service2: Arc<dyn NodeService> = Arc::new(node2.clone());
    let chan2 =
        tokio::spawn(async move { opencoder_node::fleet::run(&url, "test", service2).await });
    wait_node_ready(&app, &node_id).await;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let row = api_call(
                &app,
                "GET",
                &format!("/api/nodes/{node_id}/operators/{drift_id}"),
                Value::Null,
            )
            .await;
            if row.body["health_error"]
                .as_str()
                .is_some_and(|e| e.contains("missing"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("control plane synced health_error for drifted operator");

    // Drifted operator is blocked fail-closed (409) before dispatch!
    let blocked = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({"node_id": node_id, "operator_id": drift_id, "prompt": "should fail"}),
    )
    .await;
    assert_eq!(
        blocked.status, 409,
        "drifted operator must be blocked fail-closed: {blocked:?}"
    );

    // Healthy operator is immediately usable after restart!
    let ok_sess = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({"node_id": node_id, "operator_id": good_id, "prompt": "hello after restart"}),
    )
    .await;
    assert_eq!(ok_sess.status, 200, "{ok_sess:?}");
    let sid = ok_sess.body["id"].as_str().unwrap().to_owned();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let reply = node2
                .handle(NodeOperation::Inspect {
                    execution: ExecutionRef {
                        id: sid.clone(),
                        kind: ExecutionKind::Operator,
                    },
                })
                .await;
            if reply.body["execution"]["status"] == "idle" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("healthy operator session settled");

    chan2.abort();
    server.abort();
}

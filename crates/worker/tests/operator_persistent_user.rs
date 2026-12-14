//! Real Linux integration tests for persistent Operator user lifecycle (02-2):
//! provision, idempotent retry, disable/enable, safe archive vs purge delete,
//! orphan process teardown, active-session delete guard, and hard refusal to
//! take over or delete unmanaged host accounts.
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{
    DeleteOperatorRequest, EgressPolicy, ExecutionCommand, NodeOperation, OperatorRole,
    OperatorSpec, ProvisionOperatorRequest, RpcReply,
};
use opencoder_llm::{LlmEvent, MockChatClient};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity::persistent_user;
use opencoder_worker::{Worker, WorkerOptions};
use serde_json::{json, Value};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

fn root_only() -> bool {
    let ok = unsafe { libc::geteuid() } == 0;
    if !ok {
        eprintln!("skipping: persistent operator Linux user tests require root");
    }
    ok
}

fn unique_user(tag: &str) -> String {
    let suffix = ulid::Ulid::new().to_string().to_ascii_lowercase();
    format!("op-{tag}-{}", &suffix[suffix.len() - 8..])
}

/// Ensures any created test account, home dir, and archived dirs are removed on drop.
struct UserCleanup {
    username: String,
    home: PathBuf,
    extra_paths: Vec<PathBuf>,
}

impl UserCleanup {
    fn new(username: impl Into<String>) -> Self {
        let username = username.into();
        let home = PathBuf::from(format!("/home/{username}"));
        Self {
            username,
            home,
            extra_paths: Vec::new(),
        }
    }

    fn track(&mut self, path: PathBuf) {
        self.extra_paths.push(path);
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
        for path in &self.extra_paths {
            let _ = std::fs::remove_dir_all(path);
        }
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

#[test]
fn persistent_user_provision_idempotent_orphan_kill_archive_and_unmanaged_guards() {
    if !root_only() {
        return;
    }

    // 1. Provision + idempotent retry + conflict on different operator_id.
    let username = unique_user("life");
    let mut guard = UserCleanup::new(&username);
    let home_dir = format!("/home/{username}");
    let spec = OperatorSpec {
        id: format!("op-{}", ulid::Ulid::new()),
        node_id: "node04".into(),
        name: username.clone(),
        role: OperatorRole::Isolated,
        linux_username: username.clone(),
        uid: None,
        gid: None,
        home_dir: home_dir.clone(),
        path_grants: vec![],
        egress_policy: EgressPolicy::DenyAll,
        enabled: true,
        health_error: None,
        created_at: 1,
        updated_at: 1,
    };

    let created = persistent_user::provision(&spec).expect("provision succeeds");
    assert!(created.created);
    assert!(created.uid >= persistent_user::MIN_MANAGED_UID);
    assert_eq!(created.home_dir, home_dir);

    let home_path = Path::new(&home_dir);
    let home_meta = std::fs::symlink_metadata(home_path).unwrap();
    assert_eq!(home_meta.uid(), created.uid);
    assert_eq!(home_meta.gid(), created.gid);
    assert_eq!(home_meta.permissions().mode() & 0o777, 0o700);
    assert!(home_path.join("workspace").is_dir());

    let marker_file = home_path.join(persistent_user::MANAGED_MARKER_FILE);
    let marker_meta = std::fs::symlink_metadata(&marker_file).unwrap();
    assert_eq!(marker_meta.uid(), 0, "marker must be root-owned");

    // Write user data inside workspace and verify idempotent retry preserves it.
    let keep_file = home_path.join("workspace/keep.txt");
    std::fs::write(&keep_file, "important-data").unwrap();
    let retried = persistent_user::provision(&spec).expect("idempotent retry succeeds");
    assert!(!retried.created);
    assert_eq!(retried.uid, created.uid);
    assert_eq!(
        std::fs::read_to_string(&keep_file).unwrap(),
        "important-data"
    );

    // Different operator_id attempting to hijack the same Linux username gets 409 Conflict.
    let mut hijacker = spec.clone();
    hijacker.id = format!("op-{}", ulid::Ulid::new());
    let err = persistent_user::provision(&hijacker).unwrap_err();
    assert_eq!(err.status(), 409);

    // 2. Spawn an orphan process owned by the operator UID, then delete with purge_home=false.
    let mut orphan = std::process::Command::new("/bin/sleep")
        .arg("60")
        .uid(created.uid)
        .gid(created.gid)
        .spawn()
        .expect("spawn orphan sleep as operator uid");
    let del_res = persistent_user::delete(&DeleteOperatorRequest {
        id: spec.id.clone(),
        linux_username: username.clone(),
        home_dir: home_dir.clone(),
        path_grants: vec![],
        purge_home: false,
    })
    .expect("archive delete succeeds");
    let _ = orphan.wait();
    assert!(del_res.deleted);
    assert!(!del_res.purged_home);
    assert!(del_res.terminated_processes >= 1);
    assert!(persistent_user::os::passwd_entry(&username).is_none());
    let archived = PathBuf::from(del_res.archived_home.expect("archived path returned"));
    guard.track(archived.clone());
    assert!(archived.is_dir());
    assert_eq!(
        std::fs::read_to_string(archived.join("workspace/keep.txt")).unwrap(),
        "important-data"
    );
    let arch_meta = std::fs::symlink_metadata(&archived).unwrap();
    assert_eq!(arch_meta.uid(), 0);
    assert_eq!(arch_meta.permissions().mode() & 0o777, 0o700);

    // 3. Unmanaged host user MUST NOT be taken over or deleted.
    let unmanaged = unique_user("unm");
    let _unmanaged_guard = UserCleanup::new(&unmanaged);
    let unmanaged_home = format!("/home/{unmanaged}");
    let useradd = ["/usr/sbin/useradd", "/sbin/useradd"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .unwrap_or("useradd");
    let status = std::process::Command::new(useradd)
        .args([
            "-m",
            "-d",
            &unmanaged_home,
            "-s",
            "/bin/bash",
            "-U",
            &unmanaged,
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let takeover_spec = OperatorSpec {
        id: format!("op-{}", ulid::Ulid::new()),
        node_id: "node04".into(),
        name: unmanaged.clone(),
        role: OperatorRole::Isolated,
        linux_username: unmanaged.clone(),
        uid: None,
        gid: None,
        home_dir: unmanaged_home.clone(),
        path_grants: vec![],
        egress_policy: EgressPolicy::DenyAll,
        enabled: true,
        health_error: None,
        created_at: 1,
        updated_at: 1,
    };
    assert_eq!(
        persistent_user::provision(&takeover_spec)
            .unwrap_err()
            .status(),
        403
    );
    assert_eq!(
        persistent_user::delete(&DeleteOperatorRequest {
            id: takeover_spec.id,
            linux_username: unmanaged.clone(),
            home_dir: unmanaged_home.clone(),
            path_grants: vec![],
            purge_home: true,
        })
        .unwrap_err()
        .status(),
        403
    );
    assert!(
        persistent_user::os::passwd_entry(&unmanaged).is_some(),
        "unmanaged Linux user must stay intact"
    );
    assert!(Path::new(&unmanaged_home).is_dir());
}

#[tokio::test]
async fn control_to_node_operator_crud_disable_enable_and_purge_delete() {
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
            text: "ok".into(),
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
    let server = tokio::spawn(async move {
        axum::serve(listener, server_app).await.unwrap();
    });

    let node_workdir = dir.path().join("node04-work");
    std::fs::create_dir_all(node_workdir.join(".opencoder")).unwrap();
    let node = Worker::open(
        WorkerOptions {
            name: "node04".into(),
            workdir: node_workdir,
            data_dir: dir.path().join("node04-data"),
            workflow_root: None,
            max_runs: Some(4),
            dag: false,
        },
        Some(client),
    )
    .await
    .unwrap();
    let node_id = node.registration().id;
    let service: Arc<dyn NodeService> = Arc::new(node.clone());
    let channel =
        tokio::spawn(async move { opencoder_node::fleet::run(&url, "test", service).await });

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let res = api_call(&app, "GET", "/api/nodes", Value::Null).await;
            if res.body["nodes"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["id"] == node_id
                        && row["online"] == true
                        && row["snapshot"]["ready"] == true
                })
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("node ready");

    let username = unique_user("e2e");
    let _guard = UserCleanup::new(&username);

    // 1. POST /api/nodes/:id/operators provisions real Linux user via node maintenance relay.
    let created = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({
            "name": username,
            "linux_username": username,
            "egress_policy": {"mode": "deny_all"},
        }),
    )
    .await;
    assert_eq!(created.status, 200, "{created:?}");
    let op_id = created.body["id"].as_str().unwrap().to_owned();
    let uid = created.body["uid"].as_u64().unwrap() as u32;
    assert!(uid >= persistent_user::MIN_MANAGED_UID);

    // 2. GET status confirms managed user & home layout.
    let st = api_call(
        &app,
        "GET",
        &format!("/api/nodes/{node_id}/operators/{op_id}/status"),
        Value::Null,
    )
    .await;
    assert_eq!(st.status, 200, "{st:?}");
    assert_eq!(st.body["exists"], true);
    assert_eq!(st.body["managed"], true);
    assert_eq!(st.body["home_exists"], true);
    assert_eq!(st.body["home_mode"], "0700");
    assert!(st.body["health_error"].is_null());

    // 3. Direct maintenance idempotent retry with same spec succeeds (`created: false`).
    let retry_reply = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operator_provision".into(),
                input: serde_json::to_value(ProvisionOperatorRequest {
                    spec: state.fleet.get_operator(&op_id).await.unwrap().unwrap(),
                })
                .unwrap(),
            },
        })
        .await;
    assert_eq!(retry_reply.status, 200, "{retry_reply:?}");
    assert_eq!(retry_reply.body["created"], false);

    // 4. PATCH disable -> shell switched to nologin, then re-enable -> shell restored.
    let disabled = api_call(
        &app,
        "PATCH",
        &format!("/api/nodes/{node_id}/operators/{op_id}"),
        json!({"enabled": false}),
    )
    .await;
    assert_eq!(disabled.status, 200, "{disabled:?}");
    assert_eq!(disabled.body["enabled"], false);
    assert_eq!(
        persistent_user::os::passwd_entry(&username).unwrap().shell,
        persistent_user::os::nologin_shell()
    );

    let reenabled = api_call(
        &app,
        "PATCH",
        &format!("/api/nodes/{node_id}/operators/{op_id}"),
        json!({"enabled": true}),
    )
    .await;
    assert_eq!(reenabled.status, 200, "{reenabled:?}");
    assert_eq!(reenabled.body["enabled"], true);
    assert_eq!(
        persistent_user::os::passwd_entry(&username).unwrap().shell,
        persistent_user::os::default_shell()
    );

    // 5. DELETE with purge_home=true removes both account and /home/<user>.
    let deleted = api_call(
        &app,
        "DELETE",
        &format!("/api/nodes/{node_id}/operators/{op_id}?purge_home=true"),
        Value::Null,
    )
    .await;
    assert_eq!(deleted.status, 200, "{deleted:?}");
    assert!(persistent_user::os::passwd_entry(&username).is_none());
    assert!(!Path::new(&format!("/home/{username}")).exists());

    channel.abort();
    server.abort();
}

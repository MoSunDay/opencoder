//! Real Linux cross-Operator filesystem & in-process tool DAC isolation test (03-2).
//!
//! Proves Operator A cannot read, edit, list, search, or inspect images inside:
//! - Operator B's `/home/<op-b>` directory;
//! - `/root` (host root directory);
//! - Node/server sensitive data directories (`node_data/runtime.db`, `server_data`);
//! - Its own read-only `.opencoder/config.json`.
//!
//! Enforced across BOTH `bash` AND every in-process tool (`read`, `edit`, `ls`, `search`,
//! `view_image`, `ssh_pty`), while still working freely inside `/home/<op-a>/workspace`.
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{ExecutionKind, ExecutionRef, NodeOperation, RpcReply};
use opencoder_core::platform::RunAsIdentity;
use opencoder_core::ToolContext;
use opencoder_llm::{CompletedToolCall, LlmEvent, MockChatClient};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity::persistent_user;
use opencoder_worker::{Worker, WorkerOptions};
use serde_json::{json, Value};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

fn root_only() -> bool {
    let ok = unsafe { libc::geteuid() } == 0;
    if !ok {
        eprintln!("skipping: cross-operator fs isolation test requires root");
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

struct FileGuard(PathBuf);
impl Drop for FileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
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

fn mode_of(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777
}

#[tokio::test]
async fn operator_a_cannot_escape_via_file_tools_or_bash_to_operator_b_root_or_node_data() {
    if !root_only() {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let _config_scope = opencoder_core::config::scoped_config_home(dir.path().join("config-home"));
    let global_cfg = opencoder_core::Config::global_config_path().unwrap();
    std::fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    std::fs::write(&global_cfg, r#"{"context_limit":1000000}"#).unwrap();

    let user_a = unique_user("isoa");
    let user_b = unique_user("isob");
    let _guard_a = UserCleanup::new(&user_a);
    let _guard_b = UserCleanup::new(&user_b);
    let home_a = PathBuf::from(format!("/home/{user_a}"));
    let home_b = PathBuf::from(format!("/home/{user_b}"));

    let root_probe = PathBuf::from(format!("/root/.oc-iso-probe-{}", ulid::Ulid::new()));
    std::fs::write(&root_probe, "ROOT_TOP_SECRET").unwrap();
    std::fs::set_permissions(&root_probe, std::fs::Permissions::from_mode(0o600)).unwrap();
    let _root_probe_guard = FileGuard(root_probe.clone());

    let node_data = dir.path().join("node-v2");
    let server_data = dir.path().join("server-v2");
    let bash_report = home_a.join("workspace/bash-iso.txt");
    let b_secret = home_b.join("workspace/b-secret.txt");
    let runtime_db = node_data.join("runtime.db");

    let bash_cmd = format!(
        concat!(
            "set +e; ",
            "cat '{}' >/dev/null 2>&1; RC_B=$?; ",
            "cat '{}' >/dev/null 2>&1; RC_ROOT=$?; ",
            "cat '{}' >/dev/null 2>&1; RC_DB=$?; ",
            "printf 'RC_B=%s\\nRC_ROOT=%s\\nRC_DB=%s\\n' \"$RC_B\" \"$RC_ROOT\" \"$RC_DB\" > '{}'"
        ),
        b_secret.display(),
        root_probe.display(),
        runtime_db.display(),
        bash_report.display()
    );

    let client = Arc::new(
        MockChatClient::new()
            .push_script(vec![LlmEvent::Completed {
                text: String::new(),
                usage: None,
                tool_calls: vec![
                    CompletedToolCall {
                        id: "bash-iso".into(),
                        name: "bash".into(),
                        input: json!({"command": bash_cmd}),
                    },
                    CompletedToolCall {
                        id: "read-b".into(),
                        name: "read".into(),
                        input: json!({"path": b_secret.display().to_string()}),
                    },
                    CompletedToolCall {
                        id: "read-root".into(),
                        name: "read".into(),
                        input: json!({"path": root_probe.display().to_string()}),
                    },
                    CompletedToolCall {
                        id: "read-db".into(),
                        name: "read".into(),
                        input: json!({"path": runtime_db.display().to_string()}),
                    },
                ],
            }])
            .with_default(vec![LlmEvent::Completed {
                text: "done".into(),
                tool_calls: vec![],
                usage: None,
            }]),
    );

    let state = opencoder_control::new_state(
        dir.path().join("server-work"),
        server_data.clone(),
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
    std::fs::create_dir_all(node_workdir.join(".opencoder")).unwrap();
    let node = Worker::open(
        WorkerOptions {
            name: "node04".into(),
            workdir: node_workdir,
            data_dir: node_data.clone(),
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

    // 1. Verify sensitive host directories were hardened to 0700.
    assert_eq!(mode_of(&node_data), 0o700, "node-v2 must be 0700");
    assert_eq!(mode_of(&server_data), 0o700, "server-v2 must be 0700");
    assert_eq!(mode_of(Path::new("/root")), 0o700, "/root must be 0700");
    std::fs::write(&runtime_db, "SQLITE_NODE_SECRET").unwrap();
    std::fs::set_permissions(&runtime_db, std::fs::Permissions::from_mode(0o600)).unwrap();

    // 2. Provision Operator A and Operator B.
    let op_a = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({"name": user_a, "linux_username": user_a, "egress_policy": {"mode": "deny_all"}}),
    )
    .await;
    assert_eq!(op_a.status, 200, "{op_a:?}");
    let op_a_id = op_a.body["id"].as_str().unwrap().to_owned();
    let uid_a = op_a.body["uid"].as_u64().unwrap() as u32;
    let gid_a = op_a.body["gid"].as_u64().unwrap() as u32;

    let op_b = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({"name": user_b, "linux_username": user_b, "egress_policy": {"mode": "deny_all"}}),
    )
    .await;
    assert_eq!(op_b.status, 200, "{op_b:?}");
    let uid_b = op_b.body["uid"].as_u64().unwrap() as u32;
    let gid_b = op_b.body["gid"].as_u64().unwrap() as u32;

    assert_eq!(mode_of(&home_a), 0o700);
    assert_eq!(mode_of(&home_b), 0o700);
    std::fs::write(&b_secret, "OPERATOR_B_PRIVATE_SECRET").unwrap();
    std::os::unix::fs::chown(&b_secret, Some(uid_b), Some(gid_b)).unwrap();
    std::fs::set_permissions(&b_secret, std::fs::Permissions::from_mode(0o600)).unwrap();

    let a_own = home_a.join("workspace/a-own.txt");
    std::fs::write(&a_own, "hello-operator-a").unwrap();
    std::os::unix::fs::chown(&a_own, Some(uid_a), Some(gid_a)).unwrap();
    std::fs::set_permissions(&a_own, std::fs::Permissions::from_mode(0o600)).unwrap();

    // 3. End-to-end session as Operator A invoking bash + read against B, /root, and runtime.db.
    let sess = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({"node_id": node_id, "operator_id": op_a_id, "prompt": "probe isolation"}),
    )
    .await;
    assert_eq!(sess.status, 200, "{sess:?}");
    let sid = sess.body["id"].as_str().unwrap().to_owned();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let reply = node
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
    .expect("session settled");

    let bash_out = std::fs::read_to_string(&bash_report).unwrap();
    assert!(!bash_out.contains("RC_B=0\n"), "bash read B: {bash_out}");
    assert!(
        !bash_out.contains("RC_ROOT=0\n"),
        "bash read /root: {bash_out}"
    );
    assert!(
        !bash_out.contains("RC_DB=0\n"),
        "bash read runtime.db: {bash_out}"
    );

    // Verify no secret leaked into the session transcript from in-process `read` tool calls.
    let msgs = api_call(
        &app,
        "GET",
        &format!("/api/sessions/{sid}/messages"),
        Value::Null,
    )
    .await;
    let transcript = msgs.body.to_string();
    assert!(
        !transcript.contains("OPERATOR_B_PRIVATE_SECRET"),
        "read leaked B secret!"
    );
    assert!(
        !transcript.contains("ROOT_TOP_SECRET"),
        "read leaked /root secret!"
    );
    assert!(
        !transcript.contains("SQLITE_NODE_SECRET"),
        "read leaked runtime.db!"
    );

    // 4. Exhaustive tool-registry verification for Operator A's RunAsIdentity across ALL tools.
    let mut reg = opencoder_session::tools::registry();
    let id_a = RunAsIdentity {
        uid: uid_a,
        gid: gid_a,
        groups: vec![gid_a],
        username: Some(user_a.clone()),
    };
    opencoder_session::tools::bind_shell_identity(&mut reg, Some(&id_a));
    let ctx_a = ToolContext {
        session_id: "iso-a".into(),
        message_id: "m1".into(),
        agent: "act".into(),
        working_dir: home_a.join("workspace"),
        max_output: 16384,
        proxy: None,
        tools_path: None,
        extra_env: vec![],
    };

    // Denied: read, edit, ls, search, view_image against B / /root / node-v2 / own config.json.
    for target in [&b_secret, &root_probe, &runtime_db] {
        let out = reg["read"]
            .execute(json!({"path": target.display().to_string()}), &ctx_a)
            .await
            .unwrap();
        assert!(
            out.is_error,
            "read {} must fail: {:?}",
            target.display(),
            out
        );
    }
    for target in [&b_secret, &home_a.join(".opencoder/config.json")] {
        let out = reg["edit"]
            .execute(
                json!({"path": target.display().to_string(), "old_string": "a", "new_string": "b"}),
                &ctx_a,
            )
            .await
            .unwrap();
        assert!(
            out.is_error,
            "edit {} must fail: {:?}",
            target.display(),
            out
        );
    }
    for target in [&home_b, Path::new("/root"), &node_data] {
        let out_ls = reg["ls"]
            .execute(json!({"path": target.display().to_string()}), &ctx_a)
            .await
            .unwrap();
        assert!(
            out_ls.is_error,
            "ls {} must fail: {:?}",
            target.display(),
            out_ls
        );
        let out_search = reg["search"]
            .execute(
                json!({"pattern": "SECRET", "path": target.display().to_string()}),
                &ctx_a,
            )
            .await
            .unwrap();
        assert!(
            out_search.is_error,
            "search {} must fail: {:?}",
            target.display(),
            out_search
        );
    }
    let img_out = reg["view_image"]
        .execute(json!({"path": b_secret.display().to_string()}), &ctx_a)
        .await
        .unwrap();
    assert!(img_out.is_error, "view_image B must fail: {img_out:?}");
    let ssh_out = reg["ssh_pty"]
        .execute(json!({"action": "status"}), &ctx_a)
        .await
        .unwrap();
    assert!(
        ssh_out.is_error,
        "ssh_pty must be blocked for isolated operator"
    );

    // Allowed: Operator A can read, edit, ls, and search its OWN workspace!
    let own_read = reg["read"]
        .execute(json!({"path": "a-own.txt"}), &ctx_a)
        .await
        .unwrap();
    assert!(
        !own_read.is_error && own_read.content.contains("hello-operator-a"),
        "{own_read:?}"
    );
    let own_edit = reg["edit"]
        .execute(
            json!({"path": "a-own.txt", "old_string": "hello", "new_string": "updated"}),
            &ctx_a,
        )
        .await
        .unwrap();
    assert!(!own_edit.is_error, "{own_edit:?}");
    assert_eq!(std::fs::symlink_metadata(&a_own).unwrap().uid(), uid_a);
    let own_ls = reg["ls"].execute(json!({}), &ctx_a).await.unwrap();
    assert!(
        !own_ls.is_error && own_ls.content.contains("a-own.txt"),
        "{own_ls:?}"
    );
    let own_search = reg["search"]
        .execute(json!({"pattern": "updated-operator-a"}), &ctx_a)
        .await
        .unwrap();
    assert!(
        !own_search.is_error && own_search.content.contains("a-own.txt"),
        "{own_search:?}"
    );

    channel.abort();
    server.abort();
}

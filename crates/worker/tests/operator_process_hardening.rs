//! Real Linux integration test for non-root Operator process boundary hardening (03-4):
//! - `PR_SET_NO_NEW_PRIVS` (`NoNewPrivs:\t1` in `/proc/self/status`, blocking setuid/sudo);
//! - `umask(0o077)` (newly created files default to `0600`, dirs to `0700`);
//! - Minimal allowlisted environment (stripping `OPENCODER_SERVER_TOKEN`,
//!   `OPENCODER_ADMIN_TOKEN`, `SSH_AUTH_SOCK`, and unrelated root daemon secrets).
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{ExecutionKind, ExecutionRef, NodeOperation, RpcReply};
use opencoder_llm::{CompletedToolCall, LlmEvent, MockChatClient};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity::persistent_user;
use opencoder_worker::{Worker, WorkerOptions};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

fn root_only() -> bool {
    let ok = unsafe { libc::geteuid() } == 0;
    if !ok {
        eprintln!("skipping: process boundary hardening test requires root");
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

/// Temporarily sets process env vars and restores them on drop.
struct ScopedEnvVars(Vec<(String, Option<String>)>);

impl ScopedEnvVars {
    fn set(pairs: &[(&str, &str)]) -> Self {
        let mut saved = Vec::with_capacity(pairs.len());
        for (k, v) in pairs {
            saved.push(((*k).to_owned(), std::env::var(k).ok()));
            std::env::set_var(k, v);
        }
        Self(saved)
    }
}

impl Drop for ScopedEnvVars {
    fn drop(&mut self) {
        for (k, prev) in &self.0 {
            match prev {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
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

#[tokio::test]
async fn non_root_operator_enforces_no_new_privs_umask_077_and_clean_env() {
    if !root_only() {
        return;
    }

    let _daemon_env = ScopedEnvVars::set(&[
        ("OPENCODER_SERVER_TOKEN", "daemon-super-secret-token-999"),
        ("OPENCODER_ADMIN_TOKEN", "daemon-admin-secret-888"),
        ("SSH_AUTH_SOCK", "/root/.ssh/host-agent.sock"),
        ("HOST_DAEMON_SECRET_XYZ", "never-leak-to-operator"),
    ]);

    let dir = tempfile::tempdir().unwrap();
    let _config_scope = opencoder_core::config::scoped_config_home(dir.path().join("config-home"));
    let global_cfg = opencoder_core::Config::global_config_path().unwrap();
    std::fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    std::fs::write(&global_cfg, r#"{"context_limit":1000000}"#).unwrap();

    let username = unique_user("proc");
    let _guard = UserCleanup::new(&username);
    let home_dir = PathBuf::from(format!("/home/{username}"));
    let new_file = home_dir.join("workspace/umask-created.txt");
    let new_dir = home_dir.join("workspace/umask-created-dir");
    let report_file = home_dir.join("workspace/hardening-report.txt");

    let probe_cmd = format!(
        concat!(
            "set +e; ",
            "NNP=$(awk '/^NoNewPrivs:/ {{print $2}}' /proc/self/status); ",
            "CAPEFF=$(awk '/^CapEff:/ {{print $2}}' /proc/self/status); ",
            "UM=$(umask); ",
            "printf 'private' > '{}'; ",
            "mkdir '{}'; ",
            "SUDO_RC=1; if command -v sudo >/dev/null 2>&1; then sudo -n id >/dev/null 2>&1; SUDO_RC=$?; fi; ",
            "{{ ",
            "  printf 'NNP=%s\\nCAPEFF=%s\\nUMASK=%s\\nUSER=%s\\nLOGNAME=%s\\nHOME=%s\\nSUDO_RC=%s\\n' ",
            "    \"$NNP\" \"$CAPEFF\" \"$UM\" \"$USER\" \"$LOGNAME\" \"$HOME\" \"$SUDO_RC\"; ",
            "  printf 'ENV_DUMP_BEGIN\\n'; env; printf 'ENV_DUMP_END\\n'; ",
            "}} > '{}'"
        ),
        new_file.display(),
        new_dir.display(),
        report_file.display()
    );

    let client = Arc::new(
        MockChatClient::new()
            .push_script(vec![LlmEvent::Completed {
                text: String::new(),
                usage: None,
                tool_calls: vec![CompletedToolCall {
                    id: "proc-hardening".into(),
                    name: "bash".into(),
                    input: json!({"command": probe_cmd}),
                }],
            }])
            .with_default(vec![LlmEvent::Completed {
                text: "hardening probe complete".into(),
                tool_calls: vec![],
                usage: None,
            }]),
    );

    let state = opencoder_control::new_state(
        dir.path().join("server-work"),
        dir.path().join("server-v2"),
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
            data_dir: dir.path().join("node-v2"),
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

    let created = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({"name": username, "linux_username": username, "egress_policy": {"mode": "deny_all"}}),
    )
    .await;
    assert_eq!(created.status, 200, "{created:?}");
    let op_id = created.body["id"].as_str().unwrap().to_owned();

    let sess = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({"node_id": node_id, "operator_id": op_id, "prompt": "verify process hardening"}),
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

    let report = std::fs::read_to_string(&report_file).expect("hardening report written");
    assert!(report.contains("NNP=1\n"), "NoNewPrivs must be 1: {report}");
    assert!(
        report.contains("CAPEFF=0000000000000000\n"),
        "non-root effective capabilities must be 0: {report}"
    );
    assert!(
        report.contains("UMASK=0077\n"),
        "umask must be 0077: {report}"
    );
    assert!(report.contains(&format!("USER={username}\n")), "{report}");
    assert!(
        report.contains(&format!("LOGNAME={username}\n")),
        "{report}"
    );
    assert!(
        report.contains(&format!("HOME={}\n", home_dir.display())),
        "{report}"
    );
    assert!(
        !report.contains("SUDO_RC=0\n"),
        "sudo escalation must fail: {report}"
    );

    // Verify newly created file & directory inherited umask 0077 -> 0600 / 0700!
    assert_eq!(
        std::fs::symlink_metadata(&new_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::symlink_metadata(&new_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    // Verify ZERO daemon secret env vars leaked into the Operator subprocess!
    for secret in [
        "OPENCODER_SERVER_TOKEN",
        "daemon-super-secret-token-999",
        "OPENCODER_ADMIN_TOKEN",
        "daemon-admin-secret-888",
        "SSH_AUTH_SOCK",
        "HOST_DAEMON_SECRET_XYZ",
        "never-leak-to-operator",
    ] {
        assert!(
            !report.contains(secret),
            "secret '{secret}' leaked into Operator env:\n{report}"
        );
    }

    channel.abort();
    server.abort();
}

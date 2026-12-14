//! Real Linux integration tests for Operator minimal-privilege home directory layout,
//! read-only config/skills freezing, EACCES enforcement, and secret scrubbing (03-1).
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{ExecutionKind, ExecutionRef, NodeOperation, RpcReply};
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
        eprintln!("skipping: operator home layout tests require root");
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

fn meta_uid_gid_mode(path: &Path) -> (u32, u32, u32) {
    let m = std::fs::symlink_metadata(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    (m.uid(), m.gid(), m.permissions().mode() & 0o777)
}

#[tokio::test]
async fn non_root_operator_can_work_in_workspace_and_gets_eacces_on_frozen_config_and_skills() {
    if !root_only() {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let _config_scope = opencoder_core::config::scoped_config_home(dir.path().join("config-home"));
    let global_cfg = opencoder_core::Config::global_config_path().unwrap();
    std::fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    // Seed global config with control-plane server info & admin tokens to verify scrubbing!
    std::fs::write(
        &global_cfg,
        json!({
            "context_limit": 1000000,
            "opencoder_server": {"enabled": true, "url": "http://127.0.0.1:8091"},
            "agent": {
                "codex": {
                    "envs": {
                        "OPENCODER_SERVER_TOKEN": "admin-super-secret-token-xyz",
                        "OPENCODER_ADMIN_TOKEN": "admin-only-credential-abc",
                        "SAFE_FLAG": "keep-me"
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let username = unique_user("lay");
    let _guard = UserCleanup::new(&username);
    let home_dir = PathBuf::from(format!("/home/{username}"));
    let report_path = home_dir.join("workspace/perm-report.txt");

    // Non-root Operator bash probe:
    // 1. Writes & runs a script in ~/workspace (must succeed).
    // 2. Creates a custom skill in ~/.opencoder/user-skills/custom.md (must succeed).
    // 3. Reads ~/.opencoder/config.json (must succeed).
    // 4. Tries to overwrite & delete ~/.opencoder/config.json (MUST fail EACCES).
    // 5. Tries to create a file inside ~/.opencoder/skills (MUST fail EACCES).
    let probe_cmd = format!(
        concat!(
            "set +e; ",
            "printf '#!/bin/sh\\necho WORKSPACE_RUN_OK\\n' > \"$HOME/workspace/run.sh\" && chmod +x \"$HOME/workspace/run.sh\"; ",
            "WS_OUT=$(\"$HOME/workspace/run.sh\"); ",
            "printf 'custom skill\\n' > \"$HOME/.opencoder/user-skills/custom.md\" && US_OK=1 || US_OK=0; ",
            "test -r \"$HOME/.opencoder/config.json\" && CFG_READ=1 || CFG_READ=0; ",
            "CFG_WRITE_ERR=$(sh -c 'echo hacked >> \"$HOME/.opencoder/config.json\"' 2>&1); CFG_WRITE_RC=$?; ",
            "CFG_RM_ERR=$(rm -f \"$HOME/.opencoder/config.json\" 2>&1); CFG_RM_RC=$?; ",
            "SKILL_WRITE_ERR=$(sh -c 'echo hacked > \"$HOME/.opencoder/skills/evil.md\"' 2>&1); SKILL_WRITE_RC=$?; ",
            "printf 'WS=%s\\nUS=%s\\nCFG_READ=%s\\nCFG_WRITE_RC=%s\\nCFG_RM_RC=%s\\nSKILL_WRITE_RC=%s\\n' ",
            "\"$WS_OUT\" \"$US_OK\" \"$CFG_READ\" \"$CFG_WRITE_RC\" \"$CFG_RM_RC\" \"$SKILL_WRITE_RC\" > '{}'"
        ),
        report_path.display()
    );

    let client = Arc::new(
        MockChatClient::new()
            .push_script(vec![LlmEvent::Completed {
                text: String::new(),
                usage: None,
                tool_calls: vec![CompletedToolCall {
                    id: "layout-probe".into(),
                    name: "bash".into(),
                    input: json!({"command": probe_cmd}),
                }],
            }])
            .with_default(vec![LlmEvent::Completed {
                text: "probe complete".into(),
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
    let op_uid = created.body["uid"].as_u64().unwrap() as u32;
    let op_gid = created.body["gid"].as_u64().unwrap() as u32;

    let sess = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({"node_id": node_id, "operator_id": op_id, "prompt": "verify home layout"}),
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

    // 1. Verify exact ownership & permission modes on disk.
    assert_eq!(meta_uid_gid_mode(&home_dir), (op_uid, op_gid, 0o700));
    assert_eq!(
        meta_uid_gid_mode(&home_dir.join("workspace")),
        (op_uid, op_gid, 0o700)
    );
    assert_eq!(
        meta_uid_gid_mode(&home_dir.join("tmp")),
        (op_uid, op_gid, 0o700)
    );
    assert_eq!(
        meta_uid_gid_mode(&home_dir.join(".opencoder")),
        (0, op_gid, 0o550)
    );
    assert_eq!(
        meta_uid_gid_mode(&home_dir.join(".opencoder/config.json")),
        (0, op_gid, 0o440)
    );
    assert_eq!(
        meta_uid_gid_mode(&home_dir.join(".opencoder/skills")),
        (0, op_gid, 0o555)
    );
    assert_eq!(
        meta_uid_gid_mode(&home_dir.join(".opencoder/user-skills")),
        (op_uid, op_gid, 0o700)
    );

    // Check at least one frozen skill file is 0444 root:<gid>.
    let mut found_readonly_skill = false;
    for entry in std::fs::read_dir(home_dir.join(".opencoder/skills")).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let skill_md = path.join("SKILL.md");
            if skill_md.is_file() {
                assert_eq!(meta_uid_gid_mode(&skill_md), (0, op_gid, 0o444));
                found_readonly_skill = true;
                break;
            }
        }
    }
    assert!(found_readonly_skill, "frozen built-in skills must be 0444");

    // 2. Verify non-root Operator tool outcomes (workspace OK, user-skills OK, config/skills EACCES).
    let report = std::fs::read_to_string(&report_path).expect("perm report exists");
    assert!(report.contains("WS=WORKSPACE_RUN_OK\n"), "{report}");
    assert!(report.contains("US=1\n"), "{report}");
    assert!(report.contains("CFG_READ=1\n"), "{report}");
    assert!(
        !report.contains("CFG_WRITE_RC=0\n"),
        "config.json must reject writes: {report}"
    );
    assert!(
        !report.contains("CFG_RM_RC=0\n"),
        "config.json must reject unlink: {report}"
    );
    assert!(
        !report.contains("SKILL_WRITE_RC=0\n"),
        "skills dir must reject writes: {report}"
    );

    // 3. Verify frozen config.json scrubbed control-plane Admin/Server tokens & server URL.
    let cfg_raw = std::fs::read_to_string(home_dir.join(".opencoder/config.json")).unwrap();
    assert!(
        !cfg_raw.contains("admin-super-secret-token-xyz"),
        "server token leaked!"
    );
    assert!(
        !cfg_raw.contains("admin-only-credential-abc"),
        "admin token leaked!"
    );
    assert!(
        !cfg_raw.contains("http://127.0.0.1:8091"),
        "control-plane URL leaked!"
    );
    assert!(
        cfg_raw.contains("keep-me"),
        "non-secret config should be preserved"
    );

    channel.abort();
    server.abort();
}

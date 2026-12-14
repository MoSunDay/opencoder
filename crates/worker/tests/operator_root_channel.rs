//! Integration tests for the built-in unrestricted `root` Operator channel (02-1).
#![cfg(target_os = "linux")]

use opencoder_core::config::{LinuxIdentityMode, OperatorAccessMode, OperatorConfig};
use opencoder_core::fleet::{
    root_operator_id, EgressMode, ExecutionKind, ExecutionRef, NodeOperation, OperatorRole,
    OperatorSpec, RpcReply,
};
use opencoder_core::Config;
use opencoder_llm::{CompletedToolCall, LlmEvent, MockChatClient};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity as identity;
use opencoder_worker::{DirectoryLayout, Worker, WorkerOptions};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

fn account_exists(username: &str) -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .arg(username)
        .output()
        .is_ok_and(|output| output.status.success())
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

async fn wait_settled(node: &Worker, id: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let reply = node
                .handle(NodeOperation::Inspect {
                    execution: ExecutionRef {
                        id: id.into(),
                        kind: ExecutionKind::Operator,
                    },
                })
                .await;
            if matches!(
                reply.body["execution"]["status"].as_str(),
                Some("idle" | "done" | "error" | "cancelled")
            ) {
                return reply.body;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("root operator execution settled within timeout")
}

#[test]
fn root_operator_materialization_skips_useradd_isolated_dirs_and_release_userdel() {
    let root = tempfile::tempdir().unwrap();
    let layout = DirectoryLayout::new(root.path().join("node"), None).unwrap();
    let node_workdir = root.path().join("node-workdir");
    std::fs::create_dir_all(&node_workdir).unwrap();

    // Even when LinuxIdentityMode::Enforced is active, the built-in root channel
    // MUST NOT invoke useradd, create isolated execution dirs, or chown /root.
    let enforced = Config {
        operator: OperatorConfig {
            linux_identity: LinuxIdentityMode::Enforced,
            ..Default::default()
        },
        ..Default::default()
    };
    let spec = OperatorSpec::builtin_root("node04", 1);
    let exec_id = format!("operator-{}", ulid::Ulid::new());
    let derived_ephemeral = identity::username_for(&exec_id).unwrap();

    let env = identity::materialize_for_spec(
        &layout,
        ExecutionKind::Operator,
        &exec_id,
        &enforced,
        Some(&spec),
        &node_workdir,
    )
    .unwrap()
    .expect("root operator materializes");

    assert_eq!(env.kind, identity::OperatorEnvKind::Root);
    assert_eq!(env.home, Path::new("/root"));
    assert_eq!(env.workspace, node_workdir);
    assert!(
        env.run_as.is_none(),
        "root operator must never drop privileges"
    );
    assert!(
        !account_exists(&derived_ephemeral),
        "root operator must never trigger useradd for {derived_ephemeral}"
    );
    assert!(
        !layout
            .home_dir(ExecutionKind::Operator, &exec_id)
            .unwrap()
            .exists(),
        "root operator must not create per-execution isolated home dir"
    );
    assert!(
        !layout
            .workspace_dir(ExecutionKind::Operator, &exec_id)
            .unwrap()
            .exists(),
        "root operator must not create per-execution isolated workspace dir"
    );

    let pairs = identity::env_pairs_for_kind(
        &env.home,
        OperatorAccessMode::ReadWrite,
        identity::OperatorEnvKind::Root,
    );
    assert_eq!(pairs, vec![("HOME".to_string(), "/root".to_string())]);

    // Release must be a strict no-op (never invokes userdel or touches /root).
    identity::release_identity_for_spec(&layout, ExecutionKind::Operator, &exec_id, Some(&spec))
        .unwrap();
}

#[tokio::test]
async fn root_operator_end_to_end_discovery_diagnostics_fork_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let _config_scope = opencoder_core::config::scoped_config_home(dir.path().join("config-home"));
    let global_cfg = opencoder_core::Config::global_config_path().unwrap();
    std::fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    std::fs::write(&global_cfg, r#"{"context_limit":1000000}"#).unwrap();

    let probe_file = dir.path().join("outside-probe.txt");
    let expected_uid = unsafe { libc::geteuid() };
    let diag_cmd = format!(
        "printf 'UID=%s\\nHOME=%s\\nPWD=%s\\n' \"$(id -u)\" \"$HOME\" \"$PWD\" > '{}' && cat '{}'",
        probe_file.display(),
        probe_file.display()
    );
    let client = Arc::new(
        MockChatClient::new()
            .push_script(vec![LlmEvent::Completed {
                text: String::new(),
                usage: None,
                tool_calls: vec![CompletedToolCall {
                    id: "root-diag-1".into(),
                    name: "bash".into(),
                    input: json!({"command": diag_cmd}),
                }],
            }])
            .with_default(vec![LlmEvent::Completed {
                text: "root diagnostic complete".into(),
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

    // Open a Worker with default LinuxIdentityMode::Enforced (NO disable_operator_identity!)
    // so this test proves root Operator executions never call useradd/userdel even on an
    // enforced Linux node.
    let node_workdir = dir.path().join("node04-work");
    let node_data = dir.path().join("node04-data");
    std::fs::create_dir_all(node_workdir.join(".opencoder")).unwrap();
    let node = Worker::open(
        WorkerOptions {
            name: "node04".into(),
            workdir: node_workdir.clone(),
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
    let root_op_id = root_operator_id(&node_id);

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
    .expect("node registered and ready");

    // 1. Heartbeat snapshot exposes built-in root Operator metadata.
    let snapshot = node.snapshot();
    let root_summary = snapshot
        .operators
        .iter()
        .find(|op| op.id == root_op_id)
        .expect("node snapshot must report built-in root Operator");
    assert_eq!(root_summary.role, OperatorRole::Root);
    assert_eq!(root_summary.linux_username, "root");
    assert_eq!(root_summary.uid, Some(0));
    assert_eq!(root_summary.home_dir, "/root");
    assert_eq!(root_summary.egress_mode, EgressMode::Full);

    // 2. Control plane immediately sees `<node_id>:root` after node registration.
    let nodes = api_call(&app, "GET", "/api/nodes", Value::Null).await;
    assert_eq!(nodes.status, 200, "{nodes:?}");
    let node_row = nodes.body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == node_id)
        .expect("registered node present");
    assert_eq!(node_row["snapshot"]["operators"][0]["role"], "root");
    assert_eq!(
        node_row["snapshot"]["operators"][0]["linux_username"],
        "root"
    );
    assert_eq!(node_row["snapshot"]["operators"][0]["uid"], 0);
    assert_eq!(node_row["snapshot"]["operators"][0]["egress_mode"], "full");

    let ops = api_call(
        &app,
        "GET",
        &format!("/api/nodes/{node_id}/operators"),
        Value::Null,
    )
    .await;
    assert_eq!(ops.status, 200, "{ops:?}");
    let listed_root = ops.body["operators"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["id"] == root_op_id)
        .expect("built-in root operator registered on control plane");
    assert_eq!(listed_root["role"], "root");
    assert_eq!(listed_root["linux_username"], "root");
    assert_eq!(listed_root["uid"], 0);
    assert_eq!(listed_root["egress_policy"]["mode"], "full");

    // 3. Live maintenance `operator_status` for built-in root succeeds.
    let status = api_call(
        &app,
        "GET",
        &format!("/api/nodes/{node_id}/operators/root/status"),
        Value::Null,
    )
    .await;
    assert_eq!(status.status, 200, "{status:?}");
    assert_eq!(status.body["role"], "root");
    assert_eq!(status.body["uid"], 0);
    assert_eq!(status.body["egress_policy"], "full");

    // 4. Create a real session targeting the built-in root Operator.
    let created = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({
            "node_id": node_id,
            "operator_id": root_op_id,
            "prompt": "run root diagnostics",
        }),
    )
    .await;
    assert_eq!(created.status, 200, "{created:?}");
    let session_id = created.body["id"].as_str().unwrap().to_string();
    assert_eq!(created.body["operator_id"], root_op_id);

    let done = wait_settled(&node, &session_id).await;
    assert_eq!(done["execution"]["status"], "idle", "{done}");

    // 5. Verify diagnostic bash ran as node identity (uid=0 on root host), HOME=/root,
    //    PWD=node workdir, wrote outside isolated layout, and created ZERO ephemeral users.
    let diag_out = std::fs::read_to_string(&probe_file).expect("root bash probe output exists");
    assert!(
        diag_out.contains(&format!("UID={expected_uid}\n")),
        "unexpected uid in diagnostic output: {diag_out}"
    );
    assert!(
        diag_out.contains("HOME=/root\n"),
        "root operator must export HOME=/root, got: {diag_out}"
    );
    assert!(
        diag_out.contains(&format!("PWD={}\n", node_workdir.display())),
        "root operator must use node workdir {}, got: {diag_out}",
        node_workdir.display()
    );
    let derived_ephemeral = identity::username_for(&session_id).unwrap();
    assert!(
        !account_exists(&derived_ephemeral),
        "root operator session must not provision {derived_ephemeral}"
    );
    assert!(
        !node_data
            .join("executions/operator")
            .join(&session_id)
            .join("home")
            .exists(),
        "root operator session must not materialize isolated home dir"
    );

    // 6. Follow-up prompt on the same root session works cleanly.
    let followup = api_call(
        &app,
        "POST",
        &format!("/api/sessions/{session_id}/prompt"),
        json!({"prompt": "follow up check"}),
    )
    .await;
    assert!(followup.status < 300, "{followup:?}");
    let done2 = wait_settled(&node, &session_id).await;
    assert_eq!(done2["execution"]["status"], "idle", "{done2}");

    // 7. Forking a root session preserves the root channel without calling useradd.
    let forked = api_call(
        &app,
        "POST",
        &format!("/api/sessions/{session_id}/fork"),
        Value::Null,
    )
    .await;
    assert_eq!(forked.status, 200, "{forked:?}");
    let fork_id = forked.body["id"].as_str().unwrap().to_string();
    let fork_ephemeral = identity::username_for(&fork_id).unwrap();
    assert!(!account_exists(&fork_ephemeral));

    // 8. Deleting both root sessions succeeds without touching /root or calling userdel.
    tokio::time::timeout(Duration::from_secs(5), async {
        while state.fleet.index(&fork_id).await.unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("forked session indexed on control plane");
    for sid in [&session_id, &fork_id] {
        let deleted = api_call(&app, "DELETE", &format!("/api/sessions/{sid}"), Value::Null).await;
        assert_eq!(deleted.status, 200, "delete {sid}: {deleted:?}");
    }

    channel.abort();
    server.abort();
}

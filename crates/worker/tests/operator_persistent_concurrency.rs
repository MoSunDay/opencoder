//! Real Linux integration test for persistent Operator multi-session concurrency,
//! PGID/setsid-scoped process teardown, and terminal/delete user preservation (02-3).
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{ExecutionKind, ExecutionRef, NodeOperation, RpcReply};
use opencoder_llm::{ChatRequest, ChatStream, CompletedToolCall, LlmEvent};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity::{self as identity, persistent_user};
use opencoder_worker::{Worker, WorkerOptions};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;

fn root_only() -> bool {
    let ok = unsafe { libc::geteuid() } == 0;
    if !ok {
        eprintln!("skipping: persistent concurrency tests require root");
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

struct ScriptedByPrompt {
    scripts: Mutex<BTreeMap<String, Vec<Vec<LlmEvent>>>>,
}

impl ScriptedByPrompt {
    fn new(entries: Vec<(&str, Vec<Vec<LlmEvent>>)>) -> Self {
        let map = entries
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        Self {
            scripts: Mutex::new(map),
        }
    }
}

impl ChatStream for ScriptedByPrompt {
    fn chat_stream(
        &self,
        request: ChatRequest,
    ) -> anyhow::Result<tokio::sync::mpsc::Receiver<LlmEvent>> {
        let key = request.messages.iter().find_map(|m| {
            let raw = serde_json::to_string(m).ok()?;
            if raw.contains("SESSION_A_RUN") {
                Some("SESSION_A_RUN".to_owned())
            } else if raw.contains("SESSION_B_RUN") {
                Some("SESSION_B_RUN".to_owned())
            } else {
                None
            }
        });
        let events = {
            let mut guard = self.scripts.lock().unwrap();
            key.and_then(|k| {
                let list = guard.get_mut(&k)?;
                (!list.is_empty()).then(|| list.remove(0))
            })
            .unwrap_or_else(|| {
                vec![LlmEvent::Completed {
                    text: "done".into(),
                    tool_calls: vec![],
                    usage: None,
                }]
            })
        };
        let (tx, rx) = tokio::sync::mpsc::channel(events.len().max(1));
        for ev in events {
            let _ = tx.try_send(ev);
        }
        Ok(rx)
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

async fn wait_settled(node: &Worker, id: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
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
                Some("idle" | "done" | "error" | "cancelled" | "interrupted")
            ) {
                return reply.body;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("session {id} did not settle"))
}

fn parse_kv(raw: &str) -> BTreeMap<String, String> {
    raw.lines()
        .filter_map(|line| {
            let (k, v) = line.split_once('=')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect()
}

fn account_exists(username: &str) -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .arg(username)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[tokio::test]
async fn concurrent_sessions_on_same_persistent_operator_isolate_pgids_and_preserve_user() {
    if !root_only() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let _config_scope = opencoder_core::config::scoped_config_home(dir.path().join("config-home"));
    let global_cfg = opencoder_core::Config::global_config_path().unwrap();
    std::fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    std::fs::write(&global_cfg, r#"{"context_limit":1000000}"#).unwrap();

    let username = unique_user("conc");
    let _guard = UserCleanup::new(&username);
    let home_dir = PathBuf::from(format!("/home/{username}"));
    let a_start = home_dir.join("workspace/sub-a/a-start.txt");
    let a_done = home_dir.join("workspace/sub-a/a-done.txt");
    let b_start = home_dir.join("workspace/b-start.txt");

    let meta_snippet =
        "PGID=$(ps -o pgid= -p $$ | tr -d ' '); SID=$(ps -o sid= -p $$ | tr -d ' '); \
        printf 'UID=%s\\nGID=%s\\nHOME=%s\\nPWD=%s\\nPID=%s\\nPGID=%s\\nSID=%s\\n' \
        \"$(id -u)\" \"$(id -g)\" \"$HOME\" \"$PWD\" \"$$\" \"$PGID\" \"$SID\"";
    let cmd_a = format!(
        "{meta_snippet} > '{}'; sleep 1.2; printf 'ALIVE_AFTER_B\\n' > '{}'",
        a_start.display(),
        a_done.display()
    );
    let cmd_b = format!("{meta_snippet} > '{}'; sleep 30", b_start.display());

    let client: Arc<dyn ChatStream> = Arc::new(ScriptedByPrompt::new(vec![
        (
            "SESSION_A_RUN",
            vec![vec![LlmEvent::Completed {
                text: String::new(),
                usage: None,
                tool_calls: vec![CompletedToolCall {
                    id: "call-a".into(),
                    name: "bash".into(),
                    input: json!({"command": cmd_a}),
                }],
            }]],
        ),
        (
            "SESSION_B_RUN",
            vec![vec![LlmEvent::Completed {
                text: String::new(),
                usage: None,
                tool_calls: vec![CompletedToolCall {
                    id: "call-b".into(),
                    name: "bash".into(),
                    input: json!({"command": cmd_b}),
                }],
            }]],
        ),
    ]));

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

    let created_op = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({"name": username, "linux_username": username, "egress_policy": {"mode": "deny_all"}}),
    )
    .await;
    assert_eq!(created_op.status, 200, "{created_op:?}");
    let op_id = created_op.body["id"].as_str().unwrap().to_owned();
    let op_uid = created_op.body["uid"].as_u64().unwrap() as u32;
    let op_gid = created_op.body["gid"].as_u64().unwrap() as u32;

    let sub_a = home_dir.join("workspace/sub-a");
    std::fs::create_dir_all(&sub_a).unwrap();
    std::os::unix::fs::chown(&sub_a, Some(op_uid), Some(op_gid)).unwrap();
    std::fs::set_permissions(&sub_a, std::fs::Permissions::from_mode(0o700)).unwrap();

    // Launch 2 CONCURRENT sessions on the SAME persistent Operator.
    let (res_a, res_b) = tokio::join!(
        api_call(
            &app,
            "POST",
            "/api/sessions",
            json!({"node_id": node_id, "operator_id": op_id, "workdir": "sub-a", "prompt": "SESSION_A_RUN"}),
        ),
        api_call(
            &app,
            "POST",
            "/api/sessions",
            json!({"node_id": node_id, "operator_id": op_id, "prompt": "SESSION_B_RUN"}),
        ),
    );
    assert_eq!(res_a.status, 200, "{res_a:?}");
    assert_eq!(res_b.status, 200, "{res_b:?}");
    let sid_a = res_a.body["id"].as_str().unwrap().to_owned();
    let sid_b = res_b.body["id"].as_str().unwrap().to_owned();

    tokio::time::timeout(Duration::from_secs(10), async {
        while !(a_start.is_file() && b_start.is_file()) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("both concurrent sessions started bash");

    // Interrupt Session B mid-flight while Session A is still sleeping.
    let interrupt_b = api_call(
        &app,
        "POST",
        &format!("/api/sessions/{sid_b}/interrupt"),
        Value::Null,
    )
    .await;
    assert!(interrupt_b.status < 300, "{interrupt_b:?}");

    let done_b = wait_settled(&node, &sid_b).await;
    let done_a = wait_settled(&node, &sid_a).await;
    assert_eq!(
        done_a["execution"]["status"], "idle",
        "A must survive B cancel: {done_a}"
    );
    assert!(matches!(
        done_b["execution"]["status"].as_str(),
        Some("idle" | "cancelled" | "interrupted")
    ));
    assert_eq!(
        std::fs::read_to_string(&a_done).unwrap().trim(),
        "ALIVE_AFTER_B"
    );

    let kv_a = parse_kv(&std::fs::read_to_string(&a_start).unwrap());
    let kv_b = parse_kv(&std::fs::read_to_string(&b_start).unwrap());
    assert_eq!(kv_a["UID"], op_uid.to_string());
    assert_eq!(kv_b["UID"], op_uid.to_string());
    assert_eq!(kv_a["GID"], op_gid.to_string());
    assert_eq!(kv_b["GID"], op_gid.to_string());
    assert_eq!(kv_a["HOME"], home_dir.display().to_string());
    assert_eq!(kv_b["HOME"], home_dir.display().to_string());
    assert_eq!(kv_a["PWD"], sub_a.display().to_string());
    assert_eq!(
        kv_b["PWD"],
        home_dir.join("workspace").display().to_string()
    );
    assert_eq!(kv_a["PGID"], kv_a["SID"], "A runs in its own setsid group");
    assert_eq!(kv_b["PGID"], kv_b["SID"], "B runs in its own setsid group");
    assert_ne!(
        kv_a["PGID"], kv_b["PGID"],
        "concurrent sessions must own distinct PGIDs"
    );
    assert!(!account_exists(&identity::username_for(&sid_a).unwrap()));
    assert!(!account_exists(&identity::username_for(&sid_b).unwrap()));

    // Delete Session B, fork Session A, delete Session A + fork -> persistent user MUST stay intact!
    assert_eq!(
        api_call(
            &app,
            "DELETE",
            &format!("/api/sessions/{sid_b}"),
            Value::Null
        )
        .await
        .status,
        200
    );
    assert!(persistent_user::os::passwd_entry(&username).is_some());

    let fork_a = api_call(
        &app,
        "POST",
        &format!("/api/sessions/{sid_a}/fork"),
        Value::Null,
    )
    .await;
    assert_eq!(fork_a.status, 200, "{fork_a:?}");
    let fork_id = fork_a.body["id"].as_str().unwrap().to_owned();
    assert!(!account_exists(&identity::username_for(&fork_id).unwrap()));

    tokio::time::timeout(Duration::from_secs(5), async {
        while state.fleet.index(&fork_id).await.unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("forked session indexed on control plane");
    for sid in [&sid_a, &fork_id] {
        assert_eq!(
            api_call(&app, "DELETE", &format!("/api/sessions/{sid}"), Value::Null)
                .await
                .status,
            200
        );
    }
    let live = persistent_user::os::passwd_entry(&username)
        .expect("persistent Linux user MUST survive all session terminations & deletes");
    assert_eq!(live.uid, op_uid);
    assert!(a_done.is_file());
    assert_eq!(
        std::fs::symlink_metadata(&home_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    let del_op = api_call(
        &app,
        "DELETE",
        &format!("/api/nodes/{node_id}/operators/{op_id}?purge_home=true"),
        Value::Null,
    )
    .await;
    assert_eq!(del_op.status, 200, "{del_op:?}");
    assert!(persistent_user::os::passwd_entry(&username).is_none());

    channel.abort();
    server.abort();
}

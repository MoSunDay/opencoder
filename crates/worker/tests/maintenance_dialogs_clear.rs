#![cfg(not(windows))]
//! `dialogs_clear` maintenance command: terminal operator sessions are deleted
//! from the node store together with their journal records (so the next full
//! index report cannot resurrect them), while a still-running execution is
//! reported back as skipped and keeps its data.
mod support;

use opencoder_core::fleet::*;
use opencoder_llm::{ChatRequest, ChatStream, LlmEvent};
use opencoder_node::fleet::NodeService;
use opencoder_store::{SessionFilter, Store, TursoStore};
use opencoder_worker::Worker;
use serde_json::json;
use std::sync::Arc;
use support::*;

#[tokio::test]
async fn execution_profile_discovery_is_read_only_and_does_not_expose_settings() {
    let _config = isolated_config();
    let dir = tempfile::tempdir().unwrap();
    let node = worker(dir.path(), mock()).await;
    std::fs::write(
        dir.path().join("work/opencoder.json"),
        json!({"agent":{"runtime":{"profiles":{"private-profile":{
            "revision":1,"settings":{"envs":{"EXAMPLE_SECRET":"private-value"}}}}}}})
        .to_string(),
    )
    .unwrap();
    let reply = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "execution_profiles".into(),
                input: json!({}),
            },
        })
        .await;
    assert_eq!(reply.status, 200, "{reply:?}");
    assert_eq!(
        reply.body,
        json!({"agent":["private-profile"],"operator":["private-profile"]})
    );
    assert!(!dir.path().join("node/operator-config/config.json").exists());
    assert!(!reply.body.to_string().contains("private-value"));
    let operator = dir.path().join("node/operator-config");
    std::fs::create_dir_all(&operator).unwrap();
    std::fs::write(
        operator.join("config.json"),
        json!({"agent":{"runtime":{"profiles":{"operator-profile":{
            "revision":1,"settings":{}}}}}})
        .to_string(),
    )
    .unwrap();
    let reply = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "execution_profiles".into(),
                input: json!({}),
            },
        })
        .await;
    assert_eq!(
        reply.body,
        json!({"agent":["private-profile"],"operator":["operator-profile"]})
    );
}

/// A chat client that never answers until released, keeping an execution in
/// the running state while the maintenance call is exercised.
struct Hold {
    release: Arc<tokio::sync::Notify>,
}

impl ChatStream for Hold {
    fn chat_stream(
        &self,
        _request: ChatRequest,
    ) -> anyhow::Result<tokio::sync::mpsc::Receiver<LlmEvent>> {
        let release = self.release.clone();
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        tokio::spawn(async move {
            release.notified().await;
            let _ = tx
                .send(LlmEvent::Completed {
                    text: "released".into(),
                    tool_calls: vec![],
                    usage: None,
                })
                .await;
        });
        Ok(rx)
    }
}

async fn run_operator(node: &Worker, id: &str) {
    run_session(node, id, ExecutionKind::Operator).await;
}

async fn run_session(node: &Worker, id: &str, kind: ExecutionKind) {
    let reply = node
        .handle(NodeOperation::Create {
            assignment: assignment(node, id, kind, json!({"prompt":"hi"}), None),
        })
        .await;
    assert_eq!(reply.status, 200, "{:?}", reply);
    let detail = settled(node, id).await;
    assert_eq!(detail["execution"]["status"], "idle", "{detail}");
}

#[tokio::test]
async fn dialogs_clear_deletes_sessions_and_journal_records() {
    let _config = isolated_config();
    let dir = tempfile::tempdir().unwrap();
    let node = worker(dir.path(), mock()).await;
    run_operator(&node, "operator-drop").await;
    run_operator(&node, "operator-keep").await;
    let drop_file = dir
        .path()
        .join("node/operator/operator-drop/execution.json");
    let keep_file = dir
        .path()
        .join("node/operator/operator-keep/execution.json");
    assert!(drop_file.is_file());
    assert!(keep_file.is_file());

    let reply = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "dialogs_clear".into(),
                input: json!({"sessions": ["operator-drop", "operator-ghost"]}),
            },
        })
        .await;
    assert_eq!(reply.status, 200, "{:?}", reply);
    assert_eq!(reply.body["removed"], json!(1));
    assert_eq!(reply.body["forgotten"], json!(1));
    assert_eq!(reply.body["skipped"], json!([]));

    // Journal record is gone, so the next index report cannot resurrect it.
    assert!(!drop_file.exists());
    assert!(keep_file.is_file());

    // Session rows follow the journal: drop deleted, keep untouched.
    node.shutdown().await.unwrap();
    drop(node);
    let store = TursoStore::open(dir.path().join("node/runtime.db"))
        .await
        .unwrap();
    let sessions = store
        .list_sessions(&SessionFilter {
            limit: 100,
            // Operator executions live in their own lane since the kind tag;
            // query that lane explicitly.
            kind: Some("operator".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let ids: Vec<String> = sessions.iter().map(|s| s.id.clone()).collect();
    assert!(!ids.contains(&"operator-drop".to_string()), "{ids:?}");
    assert!(ids.contains(&"operator-keep".to_string()), "{ids:?}");
}

#[tokio::test]
async fn dialogs_clear_spares_running_executions() {
    let _config = isolated_config();
    let dir = tempfile::tempdir().unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    let hold: Arc<dyn ChatStream> = Arc::new(Hold {
        release: release.clone(),
    });
    let node = worker(dir.path(), hold).await;
    let reply = node
        .handle(NodeOperation::Create {
            assignment: assignment(
                &node,
                "operator-live",
                ExecutionKind::Operator,
                json!({"prompt":"hi"}),
                None,
            ),
        })
        .await;
    assert_eq!(reply.status, 200, "{:?}", reply);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let detail = node
                .handle(NodeOperation::Inspect {
                    execution: execution_ref(&node, "operator-live").await,
                })
                .await;
            if detail.body["execution"]["status"] == json!("running") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    let reply = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "dialogs_clear".into(),
                input: json!({"sessions": ["operator-live"]}),
            },
        })
        .await;
    assert_eq!(reply.status, 200, "{:?}", reply);
    assert_eq!(reply.body["removed"], json!(0));
    assert_eq!(reply.body["skipped"], json!(["operator-live"]));
    assert!(dir
        .path()
        .join("node/operator/operator-live/execution.json")
        .is_file());

    release.notify_one();
    let detail = settled(&node, "operator-live").await;
    assert_eq!(detail["execution"]["status"], "idle", "{detail}");
    node.shutdown().await.unwrap();
}

#[tokio::test]
async fn dialogs_clear_rejects_cross_lane_ids_and_protects_internal_sessions() {
    let _config = isolated_config();
    let dir = tempfile::tempdir().unwrap();
    let node = worker(dir.path(), mock()).await;
    run_session(&node, "operator-lane", ExecutionKind::Operator).await;
    run_session(&node, "agent-lane", ExecutionKind::Agent).await;

    let mismatch = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "dialogs_clear".into(),
                input: json!({"kind": "agent", "sessions": ["operator-lane"]}),
            },
        })
        .await;
    assert_eq!(mismatch.status, 409, "{mismatch:?}");
    assert!(dir
        .path()
        .join("node/operator/operator-lane/execution.json")
        .is_file());

    let store = TursoStore::open(dir.path().join("node/runtime.db"))
        .await
        .unwrap();
    store
        .create_session(&opencoder_store::SessionMeta {
            id: "internal-child".into(),
            title: Some("child".into()),
            agent: Some("act".into()),
            task_type: Some("subagent".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let internal = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "dialogs_clear".into(),
                input: json!({"kind": "agent", "sessions": ["internal-child"]}),
            },
        })
        .await;
    assert_eq!(internal.status, 200, "{internal:?}");
    assert_eq!(internal.body["removed"], json!(0));
    assert!(store.get_session("internal-child").await.unwrap().is_some());

    let cleared = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "dialogs_clear".into(),
                input: json!({"kind": "agent", "sessions": ["agent-lane"]}),
            },
        })
        .await;
    assert_eq!(cleared.status, 200, "{cleared:?}");
    assert_eq!(cleared.body["kind"], json!("agent"));
    assert_eq!(cleared.body["removed"], json!(1));

    let repeat = node
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "dialogs_clear".into(),
                input: json!({"kind": "agent", "sessions": ["agent-lane"]}),
            },
        })
        .await;
    assert_eq!(repeat.status, 200, "{repeat:?}");
    assert_eq!(repeat.body["removed"], json!(0));
    node.shutdown().await.unwrap();
}

#[tokio::test]
async fn delete_session_http_forgets_journal_handles_interrupted_uninitialized_and_refuses_active()
{
    let _config = isolated_config();
    let dir = tempfile::tempdir().unwrap();
    let node = worker(dir.path(), mock()).await;
    run_operator(&node, "operator-del-normal").await;
    run_operator(&node, "operator-del-interrupted").await;

    // 1. Deleting a normal settled session removes both store row and journal file.
    let reply = node
        .handle(NodeOperation::Command {
            execution: ExecutionRef {
                id: "operator-del-normal".into(),
                kind: ExecutionKind::Operator,
            },
            command: ExecutionCommand {
                action: "http".into(),
                input: json!({"method": "DELETE", "tail": "", "body": null}),
            },
        })
        .await;
    assert_eq!(reply.status, 200, "{reply:?}");
    assert!(!dir
        .path()
        .join("node/operator/operator-del-normal/execution.json")
        .exists());

    // Deleting an already-gone session returns 404 (not 400).
    let repeat = node
        .handle(NodeOperation::Command {
            execution: ExecutionRef {
                id: "operator-del-normal".into(),
                kind: ExecutionKind::Operator,
            },
            command: ExecutionCommand {
                action: "http".into(),
                input: json!({"method": "DELETE", "tail": "", "body": null}),
            },
        })
        .await;
    assert_eq!(repeat.status, 404, "{repeat:?}");

    // 2. Simulate an operator interrupted before session store initialization:
    //    journal record exists with status="interrupted", but runtime.db has no session row.
    node.shutdown().await.unwrap();
    drop(node);
    let store = TursoStore::open(dir.path().join("node/runtime.db"))
        .await
        .unwrap();
    assert!(store
        .get_session("operator-del-normal")
        .await
        .unwrap()
        .is_none());
    store
        .delete_session("operator-del-interrupted")
        .await
        .unwrap();
    drop(store);
    let rec_path = dir
        .path()
        .join("node/operator/operator-del-interrupted/execution.json");
    let mut rec_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&rec_path).unwrap()).unwrap();
    rec_json["assignment"]["index"]["status"] = json!("interrupted");
    std::fs::write(&rec_path, serde_json::to_vec_pretty(&rec_json).unwrap()).unwrap();

    let release = Arc::new(tokio::sync::Notify::new());
    let hold: Arc<dyn ChatStream> = Arc::new(Hold {
        release: release.clone(),
    });
    let node = worker(dir.path(), hold).await;
    let reply = node
        .handle(NodeOperation::Command {
            execution: ExecutionRef {
                id: "operator-del-interrupted".into(),
                kind: ExecutionKind::Operator,
            },
            command: ExecutionCommand {
                action: "http".into(),
                input: json!({"method": "DELETE", "tail": "", "body": null}),
            },
        })
        .await;
    assert_eq!(reply.status, 200, "{reply:?}");
    assert!(
        !rec_path.exists(),
        "interrupted journal record must be forgotten"
    );

    // 3. Actively running session is refused with 409 and keeps its journal record.
    let create = node
        .handle(NodeOperation::Create {
            assignment: assignment(
                &node,
                "operator-del-active",
                ExecutionKind::Operator,
                json!({"prompt": "hi"}),
                None,
            ),
        })
        .await;
    assert_eq!(create.status, 200, "{create:?}");
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let detail = node
                .handle(NodeOperation::Inspect {
                    execution: execution_ref(&node, "operator-del-active").await,
                })
                .await;
            if detail.body["execution"]["status"] == json!("running") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let conflict = node
        .handle(NodeOperation::Command {
            execution: ExecutionRef {
                id: "operator-del-active".into(),
                kind: ExecutionKind::Operator,
            },
            command: ExecutionCommand {
                action: "http".into(),
                input: json!({"method": "DELETE", "tail": "", "body": null}),
            },
        })
        .await;
    assert_eq!(conflict.status, 409, "{conflict:?}");
    assert!(dir
        .path()
        .join("node/operator/operator-del-active/execution.json")
        .is_file());

    release.notify_one();
    let _ = settled(&node, "operator-del-active").await;
    node.shutdown().await.unwrap();
}

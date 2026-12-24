//! `build` subagent nested `/bg` watchdog keepalive and parent cancel cascade tests.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::{resolve_agent, Config, Role};
use opencoder_llm::{ChatStream, CompletedToolCall};
use opencoder_session::{run_with_registry, SessionEvent, SessionState};
use opencoder_store::{BgShellStatus, Store, TursoStore};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{bg_call, pid_alive, text_turn, tool_turn, wait_for_pid_file, FnClient};

fn build_task_call(id: &str, prompt: &str) -> CompletedToolCall {
    CompletedToolCall {
        id: id.into(),
        name: "task".into(),
        input: json!({
            "description": "nested bg",
            "prompt": prompt,
            "subagent_type": "build"
        }),
    }
}

#[tokio::test]
async fn build_subagent_nested_bg_shell_survives_watchdog_and_cancels_on_parent_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let registry = opencoder_session::tools::registry();

    // Part A: 1s watchdog + 2s nested bg shell inside `build` completes cleanly.
    let (mut p_turn, mut c_turn) = (0usize, 0usize);
    let client_ok = Arc::new(FnClient::new(move |req| {
        let is_child = req
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.text().contains("BUILD_NESTED_TASK"));
        if !is_child {
            p_turn += 1;
            if p_turn == 1 {
                tool_turn(vec![build_task_call("sub-build-1", "BUILD_NESTED_TASK")])
            } else {
                text_turn("parent done")
            }
        } else {
            c_turn += 1;
            match c_turn {
                1 => tool_turn(vec![bg_call(
                    "child-bg-1",
                    "sleep 2; echo BUILD_NESTED_BG_OK".into(),
                )]),
                2 => text_turn("waiting for nested bg"),
                _ => text_turn("child summary: BUILD_NESTED_BG_OK"),
            }
        }
    }));

    let mut s1 = SessionState::new(
        "sess-build-nested-ok",
        resolve_agent("act").unwrap(),
        Config {
            model: "mock/test".into(),
            task_timeout_secs: Some(1),
            subagent_drain_secs: Some(2),
            ..Default::default()
        },
        client_ok as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_cancel(CancellationToken::new());

    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = events.clone();
    tokio::time::timeout(
        Duration::from_secs(15),
        run_with_registry(&mut s1, "delegate".into(), vec![], &registry, move |ev| {
            cb.lock().unwrap().push(ev);
        }),
    )
    .await
    .expect("build nested bg finished")
    .expect("run succeeded");

    let evs = events.lock().unwrap().clone();
    let child_bg_start = evs
        .iter()
        .position(|e| matches!(e, SessionEvent::SubagentChild { ev, .. } if matches!(ev.as_ref(), SessionEvent::BgShellStart { .. })))
        .expect("nested BgShellStart forwarded");
    let child_bg_end = evs
        .iter()
        .position(|e| matches!(e, SessionEvent::SubagentChild { ev, .. } if matches!(ev.as_ref(), SessionEvent::BgShellEnd { ok: true, .. })))
        .expect("nested BgShellEnd forwarded");
    let sub_end = evs
        .iter()
        .position(|e| matches!(e, SessionEvent::SubagentEnd { ok: true, .. }))
        .expect("build subagent survived 1s watchdog across 2s nested bg");
    assert!(child_bg_start < child_bg_end && child_bg_end < sub_end);

    // Part B: parent cancel cascades to build's nested bg shell + grandchild.
    let nested_pid_file = dir.path().join("nested_gpid.txt");
    let nested_cmd = format!("sleep 60 & echo $! > {}; wait", nested_pid_file.display());
    let (mut p2, mut c2) = (0usize, 0usize);
    let client_cancel = Arc::new(FnClient::new(move |req| {
        let is_child = req
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.text().contains("BUILD_CANCEL_TASK"));
        if !is_child {
            p2 += 1;
            if p2 == 1 {
                tool_turn(vec![build_task_call(
                    "sub-build-cancel",
                    "BUILD_CANCEL_TASK",
                )])
            } else {
                text_turn("done")
            }
        } else {
            c2 += 1;
            if c2 == 1 {
                tool_turn(vec![bg_call("child-bg-cancel", nested_cmd.clone())])
            } else {
                text_turn("waiting")
            }
        }
    }));

    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let cancel = CancellationToken::new();
    let mut s2 = SessionState::new(
        "sess-build-nested-cancel",
        resolve_agent("act").unwrap(),
        Config {
            model: "mock/test".into(),
            ..Default::default()
        },
        client_cancel as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store.clone())
    .with_cancel(cancel.clone());

    let killer = tokio::spawn({
        let pf = nested_pid_file.clone();
        let cancel = cancel.clone();
        async move {
            let gpid = wait_for_pid_file(&pf).await;
            assert!(pid_alive(gpid));
            cancel.cancel();
            gpid
        }
    });

    tokio::time::timeout(
        Duration::from_secs(10),
        run_with_registry(&mut s2, "go".into(), vec![], &registry, |_| {}),
    )
    .await
    .expect("parent cancel ended promptly")
    .expect("ok");
    let nested_gpid = killer.await.unwrap();

    tokio::time::timeout(Duration::from_secs(2), async {
        while pid_alive(nested_gpid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("nested build bg grandchild killed on parent cancel");

    let tasks = store
        .list_subagent_tasks("sess-build-nested-cancel")
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    let child_shells = store
        .list_bg_shells(&tasks[0].child_session_id)
        .await
        .unwrap();
    assert_eq!(child_shells.len(), 1);
    assert_eq!(child_shells[0].status, BgShellStatus::Cancelled);
}

use std::time::Duration;

use opencoder_core::{Tool, ToolContext};
use serde_json::json;

use super::*;
use crate::tools::bash::BashTool;
use crate::tools::bg::test_registry_mutex;

fn ctx(session_id: &str, dir: &std::path::Path) -> ToolContext {
    ToolContext {
        extra_env: vec![],
        session_id: session_id.into(),
        message_id: "msg-bg-launch".into(),
        agent: "act".into(),
        working_dir: dir.to_path_buf(),
        max_output: 100_000,
        proxy: None,
        tools_path: None,
    }
}

#[test]
fn background_requested_accepts_only_explicit_bool_true() {
    assert!(background_requested(
        &json!({"command": "echo hi", "background": true})
    ));
    assert!(!background_requested(
        &json!({"command": "echo hi", "background": false})
    ));
    assert!(!background_requested(&json!({"command": "echo hi"})));
    assert!(!background_requested(
        &json!({"command": "echo hi", "background": null})
    ));
    assert!(!background_requested(
        &json!({"command": "echo hi", "background": "true"})
    ));
    assert!(!background_requested(
        &json!({"command": "echo hi", "background": 1})
    ));
}

#[test]
fn bash_schema_exposes_minimal_background_param_and_hides_timeout() {
    let schema = BashTool::default().parameters();
    let props = schema.get("properties").expect("properties");
    assert!(props.get("command").is_some());
    assert!(props.get("workdir").is_some());
    let bg = props
        .get("background")
        .expect("background parameter present");
    assert_eq!(bg.get("type").and_then(|v| v.as_str()), Some("boolean"));
    assert!(props.get("timeout").is_none());
}

#[tokio::test]
async fn bash_background_true_returns_immediately_streams_to_file_and_completes() {
    let _g = test_registry_mutex().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let sid = "sess-bg-complete-test";
    clear_for_session(sid);

    let out = BashTool::default()
        .execute(
            json!({"command": "echo line1; sleep 0.2; echo line2", "background": true}),
            &ctx(sid, dir.path()),
        )
        .await
        .unwrap();
    assert!(!out.is_error, "launch failed: {}", out.content);
    assert!(
        out.content.starts_with("bg bg-"),
        "unexpected ack: {}",
        out.content
    );
    assert!(
        out.content.contains("pid "),
        "ack missing pid: {}",
        out.content
    );

    let snaps = list_for_session(sid);
    assert_eq!(snaps.len(), 1);
    let bg_id = snaps[0].bg_id.clone();
    assert!(snaps[0].output_path.is_file());

    // Wait for completion.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(s) = get_for_session(sid, &bg_id) {
                if s.status.is_terminal() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("bg shell completed");

    let done = get_for_session(sid, &bg_id).unwrap();
    assert_eq!(done.status, BgShellStatus::Completed);
    assert_eq!(done.exit_code, Some(0));
    let content = std::fs::read_to_string(&done.output_path).unwrap();
    assert!(
        content.contains("line1") && content.contains("line2"),
        "output: {content}"
    );

    clear_for_session(sid);
}

#[tokio::test]
async fn session_isolation_and_stop_kill_process_group_only_in_owner_session() {
    let _g = test_registry_mutex().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let sid_a = "sess-bg-iso-a";
    let sid_b = "sess-bg-iso-b";
    clear_for_session(sid_a);
    clear_for_session(sid_b);

    let child_pid_file = dir.path().join("child.pid");
    let cmd = format!("sleep 60 & echo $! > {}; wait", child_pid_file.display());
    let out = BashTool::default()
        .execute(
            json!({"command": cmd, "background": true}),
            &ctx(sid_a, dir.path()),
        )
        .await
        .unwrap();
    assert!(!out.is_error, "launch failed: {}", out.content);

    tokio::time::timeout(Duration::from_secs(5), async {
        while !child_pid_file.exists() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("descendant pid published");
    let descendant_pid = std::fs::read_to_string(&child_pid_file)
        .unwrap()
        .trim()
        .to_string();

    let snaps_a = list_for_session(sid_a);
    assert_eq!(snaps_a.len(), 1);
    let bg_id = snaps_a[0].bg_id.clone();

    // Another session cannot see or stop session A's shell.
    assert!(list_for_session(sid_b).is_empty());
    assert!(get_for_session(sid_b, &bg_id).is_none());
    assert_eq!(stop_for_session(sid_b, &bg_id), StopOutcome::NotFound);

    // Owner stops it -> Cancelled and process group descendant dies.
    assert_eq!(stop_for_session(sid_a, &bg_id), StopOutcome::Stopped);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(s) = get_for_session(sid_a, &bg_id) {
                if s.status == BgShellStatus::Cancelled {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("stopped bg shell reaches Cancelled");

    let is_dead_or_zombie = |pid: &str| {
        let proc_dir = std::path::Path::new("/proc").join(pid);
        if !proc_dir.exists() {
            return true;
        }
        std::fs::read_to_string(proc_dir.join("stat"))
            .ok()
            .and_then(|s| s.rsplit(')').next().map(str::to_owned))
            .is_some_and(|rest| rest.trim_start().split(' ').next() == Some("Z"))
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while !is_dead_or_zombie(&descendant_pid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("descendant process killed with process group");

    assert_eq!(
        stop_for_session(sid_a, &bg_id),
        StopOutcome::AlreadyFinished(BgShellStatus::Cancelled)
    );
    clear_for_session(sid_a);
    clear_for_session(sid_b);
}

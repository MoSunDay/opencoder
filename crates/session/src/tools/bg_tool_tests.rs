use std::time::Duration;

use opencoder_core::{Tool, ToolContext};
use serde_json::json;

use super::*;
use crate::tools::bash::bg_launch::{
    clear_for_session, get_for_session, list_for_session, BgShellStatus,
};
use crate::tools::bash::BashTool;
use crate::tools::bg::test_registry_mutex;

fn ctx(session_id: &str, dir: &std::path::Path) -> ToolContext {
    ToolContext {
        extra_env: vec![],
        session_id: session_id.into(),
        message_id: "msg-bg-tool".into(),
        agent: "act".into(),
        working_dir: dir.to_path_buf(),
        max_output: 100_000,
        proxy: None,
        tools_path: None,
    }
}

#[tokio::test]
async fn invalid_action_and_missing_ids_return_model_visible_errors() {
    let out = run("sess-err", None, &json!({})).await;
    assert!(out.is_error && out.content.contains("action must be"));

    let out = run("sess-err", None, &json!({"action": "bogus"})).await;
    assert!(out.is_error && out.content.contains("action must be"));

    let out = run("sess-err", None, &json!({"action": "read"})).await;
    assert!(out.is_error && out.content.contains("requires an id"));

    let out = run("sess-err", None, &json!({"action": "stop"})).await;
    assert!(out.is_error && out.content.contains("requires an id"));

    let out = run("sess-empty-list", None, &json!({"action": "list"})).await;
    assert!(!out.is_error && out.content == "no background shells");
}

#[tokio::test]
async fn bg_list_and_read_paginate_output_with_line_window_semantics() {
    let _g = test_registry_mutex().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let sid = "sess-bg-tool-read";
    clear_for_session(sid);

    let launch_out = BashTool::default()
        .execute(
            json!({
                "command": "for i in $(seq 1 12); do echo \"row-$i\"; done",
                "background": true
            }),
            &ctx(sid, dir.path()),
        )
        .await
        .unwrap();
    assert!(!launch_out.is_error, "{}", launch_out.content);

    let bg_id = list_for_session(sid)[0].bg_id.clone();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !get_for_session(sid, &bg_id).is_some_and(|s| s.status.is_terminal()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("bg shell completed");

    // list shows completed shell with exit code and command preview.
    let listed = run(sid, None, &json!({"action": "list"})).await;
    assert!(!listed.is_error, "{}", listed.content);
    assert!(listed.content.contains(&bg_id), "{}", listed.content);
    assert!(listed.content.contains("completed"), "{}", listed.content);
    assert!(listed.content.contains("exit 0"), "{}", listed.content);

    // read supports offset + limit pagination with 1-based line numbers.
    let page1 = run(
        sid,
        None,
        &json!({"action": "read", "id": bg_id, "offset": 1, "limit": 4}),
    )
    .await;
    assert!(!page1.is_error, "{}", page1.content);
    assert!(page1.content.contains("12 lines"), "{}", page1.content);
    assert!(page1.content.contains("1: row-1"), "{}", page1.content);
    assert!(page1.content.contains("4: row-4"), "{}", page1.content);
    assert!(!page1.content.contains("5: row-5"), "{}", page1.content);

    let page2 = run(
        sid,
        None,
        &json!({"action": "read", "id": bg_id, "offset": 5, "limit": 3}),
    )
    .await;
    assert!(!page2.is_error, "{}", page2.content);
    assert!(page2.content.contains("5: row-5"), "{}", page2.content);
    assert!(page2.content.contains("7: row-7"), "{}", page2.content);
    assert!(!page2.content.contains("8: row-8"), "{}", page2.content);

    // Invalid limit < 1 rejected cleanly.
    let bad = run(
        sid,
        None,
        &json!({"action": "read", "id": bg_id, "limit": 0}),
    )
    .await;
    assert!(bad.is_error && bad.content.contains("at least 1"));

    clear_for_session(sid);
}

#[tokio::test]
async fn bg_stop_is_idempotent_and_strictly_isolated_across_sessions() {
    let _g = test_registry_mutex().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let sid_owner = "sess-bg-tool-owner";
    let sid_other = "sess-bg-tool-other";
    clear_for_session(sid_owner);
    clear_for_session(sid_other);

    let launch_out = BashTool::default()
        .execute(
            json!({"command": "echo alive; sleep 60", "background": true}),
            &ctx(sid_owner, dir.path()),
        )
        .await
        .unwrap();
    assert!(!launch_out.is_error, "{}", launch_out.content);
    let bg_id = list_for_session(sid_owner)[0].bg_id.clone();

    // Another session cannot list, read, or stop the owner's shell.
    assert_eq!(
        run(sid_other, None, &json!({"action": "list"}))
            .await
            .content,
        "no background shells"
    );
    let foreign_read = run(sid_other, None, &json!({"action": "read", "id": bg_id})).await;
    assert!(foreign_read.is_error && foreign_read.content.contains("no background shell"));
    let foreign_stop = run(sid_other, None, &json!({"action": "stop", "id": bg_id})).await;
    assert!(foreign_stop.is_error && foreign_stop.content.contains("no background shell"));

    // Owner stops it once -> Stopped; waits for Cancelled; second stop is idempotent Ok.
    let first_stop = run(sid_owner, None, &json!({"action": "stop", "id": bg_id})).await;
    assert!(!first_stop.is_error && first_stop.content.contains("stopped bg"));

    tokio::time::timeout(Duration::from_secs(5), async {
        while !get_for_session(sid_owner, &bg_id)
            .is_some_and(|s| s.status == BgShellStatus::Cancelled)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("bg shell reached Cancelled");

    let second_stop = run(sid_owner, None, &json!({"action": "stop", "id": bg_id})).await;
    assert!(!second_stop.is_error && second_stop.content.contains("already cancelled"));

    clear_for_session(sid_owner);
    clear_for_session(sid_other);
}

#[tokio::test]
async fn bg_falls_back_to_persisted_store_rows_after_memory_cleared() {
    use opencoder_store::{BgShellRecord, BgShellStatus as StoreStatus, SessionMeta, TursoStore};

    let dir = tempfile::tempdir().unwrap();
    let log_path = dir.path().join("bg-persisted.log");
    std::fs::write(&log_path, "alpha\nbeta\ngamma\n").unwrap();

    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let sid = "sess-bg-store-fallback";
    store
        .create_session(&SessionMeta {
            kind: None,
            id: sid.into(),
            title: None,
            agent: None,
            model: None,
            workdir_hash: None,
            created_at: 1,
            updated_at: 1,
            summary: None,
            summary_seq: None,
            summary_images: vec![],
            handoff_seq: None,
            handoff_plan: None,
            skill: None,
            task_type: None,
            requirement: None,
        })
        .await
        .unwrap();
    store
        .create_bg_shell(&BgShellRecord {
            bg_id: "bg-hist-1".into(),
            session_id: sid.into(),
            command: "echo persisted".into(),
            workdir: dir.path().to_string_lossy().into_owned(),
            pid: 5555,
            status: StoreStatus::Completed,
            exit_code: Some(0),
            output_path: log_path.to_string_lossy().into_owned(),
            started_at: 1000,
            completed_at: Some(2500),
            summary: Some("ok".into()),
        })
        .await
        .unwrap();

    let listed = run(sid, Some(&store), &json!({"action": "list"})).await;
    assert!(!listed.is_error, "{}", listed.content);
    assert!(listed.content.contains("bg-hist-1"));
    assert!(listed.content.contains("completed"));

    let page = run(
        sid,
        Some(&store),
        &json!({"action": "read", "id": "bg-hist-1", "offset": 2, "limit": 2}),
    )
    .await;
    assert!(!page.is_error, "{}", page.content);
    assert!(page.content.contains("2: beta"));
    assert!(page.content.contains("3: gamma"));

    let stop = run(
        sid,
        Some(&store),
        &json!({"action": "stop", "id": "bg-hist-1"}),
    )
    .await;
    assert!(!stop.is_error, "{}", stop.content);
    assert!(stop.content.contains("already completed"));
}

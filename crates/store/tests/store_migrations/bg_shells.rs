//! v44: session-scoped background shell ledger (`bg_shells`). A v43 database
//! upgrades in place without losing existing sessions, messages, or subagent
//! tasks; reopening is idempotent; duplicate `(session_id, bg_id)` pairs are
//! rejected by the unique index.

use opencoder_core::Message;
use opencoder_store::{
    BgShellRecord, BgShellStatus, SessionMeta, Store, SubagentStatus, SubagentTaskRecord,
    TursoStore,
};

fn meta(id: &str) -> SessionMeta {
    SessionMeta {
        kind: None,
        id: id.into(),
        title: Some(id.into()),
        agent: Some("act".into()),
        model: Some("m".into()),
        workdir_hash: None,
        created_at: 10,
        updated_at: 10,
        summary: None,
        summary_seq: None,
        summary_images: vec![],
        handoff_seq: None,
        handoff_plan: None,
        skill: None,
        task_type: None,
        requirement: None,
    }
}

fn subagent(task_id: &str, parent: &str, child: &str) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: task_id.into(),
        name: Some("steady-fox".into()),
        parent_session_id: parent.into(),
        child_session_id: child.into(),
        parent_message_id: None,
        agent: "build".into(),
        prompt: "verify build".into(),
        result: Some("ok".into()),
        status: SubagentStatus::Completed,
        ok: Some(true),
        started_at: 10,
        completed_at: Some(20),
    }
}

fn bg_shell(session_id: &str, bg_id: &str) -> BgShellRecord {
    BgShellRecord {
        bg_id: bg_id.into(),
        session_id: session_id.into(),
        command: "sleep 1".into(),
        workdir: "/tmp".into(),
        pid: 12345,
        status: BgShellStatus::Running,
        exit_code: None,
        output_path: format!("/tmp/{bg_id}.log"),
        started_at: 100,
        completed_at: None,
        summary: None,
    }
}

#[tokio::test]
async fn v43_database_migrates_to_v44_preserving_existing_data() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("v43.db");
    {
        let store = TursoStore::open(&db_path).await.unwrap();
        store.create_session(&meta("p1")).await.unwrap();
        store.create_session(&meta("c1")).await.unwrap();
        store
            .append_message("p1", &Message::user("m1", "hello before upgrade"))
            .await
            .unwrap();
        store
            .create_subagent_task(&subagent("t1", "p1", "c1"))
            .await
            .unwrap();

        // Rewind to the exact v43 shape: drop bg_shells and stamp version = 43.
        let conn = store.conn().await.unwrap();
        conn.execute("DROP TABLE bg_shells", ()).await.unwrap();
        conn.execute("UPDATE schema_version SET version = 43", ())
            .await
            .unwrap();
    }

    let store = TursoStore::open(&db_path).await.unwrap();
    // Schema watermark upgraded to v44.
    let conn = store.conn().await.unwrap();
    let mut rows = conn
        .query("SELECT version FROM schema_version", ())
        .await
        .unwrap();
    let ver: i64 = rows.next().await.unwrap().unwrap().get(0).unwrap();
    assert_eq!(ver, opencoder_store::turso_store::schema_watermark());

    // Pre-existing session, message, and subagent task survived losslessly.
    assert!(store.get_session("p1").await.unwrap().is_some());
    let msgs = store.load_messages("p1").await.unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].id, "m1");
    let tasks = store.list_subagent_tasks("p1").await.unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].task_id, "t1");

    // New bg_shells table is live with unique (session_id, bg_id) index.
    store
        .create_bg_shell(&bg_shell("p1", "bg-1"))
        .await
        .unwrap();
    assert!(
        store
            .create_bg_shell(&bg_shell("p1", "bg-1"))
            .await
            .is_err(),
        "duplicate (session_id, bg_id) must fail unique index"
    );
    store
        .complete_bg_shell("p1", "bg-1", true, Some(0), Some("done"))
        .await
        .unwrap();

    // Reopening replays bootstrap over migrated DB: idempotent and keeps rows.
    drop(conn);
    drop(store);
    let store = TursoStore::open(&db_path).await.unwrap();
    let shells = store.list_bg_shells("p1").await.unwrap();
    assert_eq!(shells.len(), 1);
    assert_eq!(shells[0].status, BgShellStatus::Completed);
    assert_eq!(shells[0].exit_code, Some(0));
}

//! v43: the subagent result readback. A database written before the alias
//! column opens, migrates, and keeps every pre-existing row readable with a
//! `NULL` alias; a stale `schema_version` replayed over current tables is
//! idempotent (guarded ADD COLUMN + IF NOT EXISTS index).

use opencoder_store::{SessionMeta, Store, SubagentStatus, SubagentTaskRecord, TursoStore};


fn meta(id: &str) -> SessionMeta {
    SessionMeta {
        kind: None,
        id: id.into(),
        title: Some(id.into()),
        agent: Some("build".into()),
        model: Some("m".into()),
        workdir_hash: None,
        created_at: 0,
        updated_at: 0,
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

fn rec(task_id: &str, parent: &str, child: &str, name: Option<&str>) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: task_id.into(),
        name: name.map(str::to_string),
        parent_session_id: parent.into(),
        child_session_id: child.into(),
        parent_message_id: None,
        agent: "explore".into(),
        prompt: "p".into(),
        result: None,
        status: SubagentStatus::Running,
        ok: None,
        started_at: 0,
        completed_at: None,
    }
}

/// A v42 database (pre-alias subagent_tasks, schema_version = 42) upgrades in
/// place: the column is added, the unique index lands, and the old row keeps
/// reading back with `name == None`. The stale shape is produced by dropping
/// the column from a store-built database and rewinding the recorded version,
/// so the migration runs against the exact DDL bootstrap ships.
#[tokio::test]
async fn v42_database_migrates_and_legacy_rows_keep_null_alias() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("v42.db");
    {
        let store = TursoStore::open(&db_path).await.unwrap();
        store.create_session(&meta("p1")).await.unwrap();
        store
            .create_subagent_task(&rec("t-old", "p1", "p1", None))
            .await
            .unwrap();
        // Rewind to the v42 shape: drop the alias column, stamp the old version.
        let conn = store.conn().await.unwrap();
        conn.execute("ALTER TABLE subagent_tasks DROP COLUMN name", ())
            .await
            .unwrap();
        conn.execute("UPDATE schema_version SET version = 42", ())
            .await
            .unwrap();
    }

    let store = TursoStore::open(&db_path).await.unwrap();
    let tasks = store.list_subagent_tasks("p1").await.unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].task_id, "t-old");
    assert_eq!(tasks[0].name, None, "legacy rows keep a NULL alias");

    // New rows carry the alias through the same database.
    store.create_session(&meta("c1")).await.unwrap();
    store
        .create_subagent_task(&rec("t-new", "p1", "c1", Some("calm-heron")))
        .await
        .unwrap();
    let got = store.get_subagent_task("t-new").await.unwrap().unwrap();
    assert_eq!(got.name.as_deref(), Some("calm-heron"));

    // Reopening replays bootstrap over the migrated database: idempotent.
    drop(store);
    let store = TursoStore::open(&db_path).await.unwrap();
    let again = store.get_subagent_task("t-new").await.unwrap().unwrap();
    assert_eq!(again.name.as_deref(), Some("calm-heron"));
}

/// Duplicate `(parent_session_id, task_id)` rows violate the identity
/// contract behind the readback (one row per tool call) and are rejected.
#[tokio::test]
async fn duplicate_parent_task_pair_is_rejected() {
    let store = TursoStore::open_memory().await.unwrap();
    store.create_session(&meta("p1")).await.unwrap();
    store.create_session(&meta("c1")).await.unwrap();
    store
        .create_subagent_task(&rec("t-dup", "p1", "c1", Some("a")))
        .await
        .unwrap();
    let again = store.create_subagent_task(&rec("t-dup", "p1", "c1", Some("b"))).await;
    assert!(again.is_err(), "duplicate (parent, task_id) must hit the unique index");
}

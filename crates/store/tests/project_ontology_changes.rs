use opencoder_store::project::{
    NewOntologyChange, OntologyChangeAction, OntologyChangeError, OntologyChangeScope,
    OntologyTargetKind,
};
use opencoder_store::{
    ProjectGoalRecord, ProjectGoalStatus, ProjectInitiativeRecord, ProjectStore, TursoStore,
};

const ENTITY_A: &str = "11111111-1111-4111-8111-111111111111";
const ENTITY_B: &str = "22222222-2222-4222-8222-222222222222";
const REL_A: &str = "33333333-3333-4333-8333-333333333333";

fn goal(id: &str, title: &str) -> ProjectGoalRecord {
    ProjectGoalRecord {
        summary: Default::default(),
        people: Default::default(),
        id: id.into(),
        title: title.into(),
        detail_md: None,
        status: ProjectGoalStatus::Active,
        sort: 0,
        created_at: 100,
        updated_at: 100,
    }
}

fn initiative(id: &str, goal_id: Option<&str>, title: &str) -> ProjectInitiativeRecord {
    ProjectInitiativeRecord {
        summary: Default::default(),
        people: Default::default(),
        id: id.into(),
        goal_id: goal_id.map(str::to_owned),
        title: title.into(),
        detail_md: None,
        sort: 0,
        created_at: 100,
        updated_at: 100,
    }
}

fn entry(
    kind: OntologyTargetKind,
    target_id: &str,
    action: OntologyChangeAction,
    note: &str,
    rev: Option<i64>,
) -> NewOntologyChange {
    NewOntologyChange {
        env_key: "debug".into(),
        target_kind: kind,
        target_id: target_id.into(),
        action,
        note: note.into(),
        recorded_revision: rev,
        recorded_by: Some("editor-a".into()),
    }
}

#[tokio::test]
async fn upsert_preserves_id_and_created_at_while_replace_prunes_env_scope() {
    let store = TursoStore::open_memory().await.unwrap();
    store
        .create_goal(&goal("pg-1", "Project Alpha"))
        .await
        .unwrap();

    let first = store
        .upsert_ontology_changes(
            OntologyChangeScope::Project,
            "pg-1",
            None,
            &[
                entry(
                    OntologyTargetKind::Entity,
                    ENTITY_A,
                    OntologyChangeAction::Create,
                    "initial",
                    Some(1),
                ),
                entry(
                    OntologyTargetKind::Relationship,
                    REL_A,
                    OntologyChangeAction::Update,
                    "edge",
                    Some(2),
                ),
            ],
            1000,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.len(), 2);
    assert!(first[0].id.starts_with("poc-"));
    let entity_a_id = first
        .iter()
        .find(|item| item.target_id == ENTITY_A)
        .unwrap()
        .id
        .clone();

    // Upserting the same entity updates action/note/revision/updated_at without losing id/created_at.
    let updated = store
        .upsert_ontology_changes(
            OntologyChangeScope::Project,
            "pg-1",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                &ENTITY_A.to_uppercase(),
                OntologyChangeAction::Update,
                "revised note",
                Some(3),
            )],
            2000,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.len(), 2);
    let after = updated
        .iter()
        .find(|item| item.target_id == ENTITY_A)
        .unwrap();
    assert_eq!(after.id, entity_a_id);
    assert_eq!(after.created_at, 1000);
    assert_eq!(after.updated_at, 2000);
    assert_eq!(after.action, OntologyChangeAction::Update);
    assert_eq!(after.note, "revised note");
    assert_eq!(after.recorded_revision, Some(3));

    // Also add an entry in another env to verify replace only prunes the specified env.
    let other_env = NewOntologyChange {
        env_key: "staging".into(),
        ..entry(
            OntologyTargetKind::Entity,
            ENTITY_B,
            OntologyChangeAction::Create,
            "staging",
            Some(1),
        )
    };
    store
        .upsert_ontology_changes(
            OntologyChangeScope::Project,
            "pg-1",
            None,
            &[other_env],
            2500,
        )
        .await
        .unwrap();

    let replaced = store
        .upsert_ontology_changes(
            OntologyChangeScope::Project,
            "pg-1",
            Some("debug"),
            &[entry(
                OntologyTargetKind::Entity,
                ENTITY_B,
                OntologyChangeAction::Delete,
                "only b",
                Some(4),
            )],
            3000,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replaced.len(), 2);
    assert!(replaced
        .iter()
        .any(|item| item.env_key == "debug" && item.target_id == ENTITY_B));
    assert!(replaced
        .iter()
        .any(|item| item.env_key == "staging" && item.target_id == ENTITY_B));

    // Replace with empty slice clears the target env while keeping other envs intact.
    let cleared = store
        .upsert_ontology_changes(
            OntologyChangeScope::Project,
            "pg-1",
            Some("debug"),
            &[],
            4000,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cleared.len(), 1);
    assert_eq!(cleared[0].env_key, "staging");
}

#[tokio::test]
async fn rejects_missing_scope_invalid_payloads_and_deletes_single_record() {
    let store = TursoStore::open_memory().await.unwrap();
    let missing = store
        .upsert_ontology_changes(
            OntologyChangeScope::Project,
            "pg-missing",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                ENTITY_A,
                OntologyChangeAction::Update,
                "",
                None,
            )],
            1000,
        )
        .await
        .unwrap();
    assert!(missing.is_none());

    store
        .create_initiative(&initiative("pi-1", None, "Standalone"))
        .await
        .unwrap();
    let bad = store
        .upsert_ontology_changes(
            OntologyChangeScope::Initiative,
            "pi-1",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                "not-a-uuid",
                OntologyChangeAction::Update,
                "",
                None,
            )],
            1000,
        )
        .await
        .unwrap_err();
    assert!(bad.is::<OntologyChangeError>());

    let rows = store
        .upsert_ontology_changes(
            OntologyChangeScope::Initiative,
            "pi-1",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                ENTITY_A,
                OntologyChangeAction::Create,
                "ok",
                Some(1),
            )],
            1000,
        )
        .await
        .unwrap()
        .unwrap();
    let change_id = rows[0].id.clone();

    // Deleting with wrong scope or wrong id returns false.
    assert!(!store
        .delete_ontology_change(OntologyChangeScope::Project, "pi-1", &change_id)
        .await
        .unwrap());
    assert!(!store
        .delete_ontology_change(OntologyChangeScope::Initiative, "pi-1", "poc-nonexistent")
        .await
        .unwrap());
    assert!(store
        .delete_ontology_change(OntologyChangeScope::Initiative, "pi-1", &change_id)
        .await
        .unwrap());
    assert!(store
        .list_ontology_changes(Some((OntologyChangeScope::Initiative, "pi-1")))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn deleting_goal_cleans_goal_changes_and_preserves_detached_initiative_changes() {
    let store = TursoStore::open_memory().await.unwrap();
    store.create_goal(&goal("pg-1", "Project")).await.unwrap();
    store
        .create_initiative(&initiative("pi-1", Some("pg-1"), "Sub-item"))
        .await
        .unwrap();
    store
        .upsert_ontology_changes(
            OntologyChangeScope::Project,
            "pg-1",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                ENTITY_A,
                OntologyChangeAction::Update,
                "goal",
                Some(1),
            )],
            100,
        )
        .await
        .unwrap();
    store
        .upsert_ontology_changes(
            OntologyChangeScope::Initiative,
            "pi-1",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                ENTITY_B,
                OntologyChangeAction::Create,
                "init",
                Some(1),
            )],
            100,
        )
        .await
        .unwrap();

    assert!(store.delete_goal("pg-1").await.unwrap());
    let all = store.list_ontology_changes(None).await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].scope_type, OntologyChangeScope::Initiative);
    assert_eq!(all[0].scope_id, "pi-1");

    assert!(store.delete_initiative("pi-1").await.unwrap());
    assert!(store.list_ontology_changes(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn warm_open_of_preexisting_v43_database_installs_table_without_bumping_schema_version() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("store.db");
    let first = TursoStore::open(&db_path).await.unwrap();
    drop(first);

    // Simulate a preexisting v43 database created before project_ontology_changes existed.
    let db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    let mut before_rows = conn
        .query("SELECT version FROM schema_version LIMIT 1", ())
        .await
        .unwrap();
    let before_ver = before_rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get::<i64>(0)
        .unwrap();
    drop(before_rows);
    conn.execute("DROP TABLE IF EXISTS project_ontology_changes", ())
        .await
        .unwrap();
    drop(conn);
    drop(db);

    // Re-opening must detect the missing table in bootstrap_is_noop and recreate it cleanly.
    let reopened = TursoStore::open(&db_path).await.unwrap();
    reopened
        .create_goal(&goal("pg-upgrade", "Upgraded"))
        .await
        .unwrap();
    let saved = reopened
        .upsert_ontology_changes(
            OntologyChangeScope::Project,
            "pg-upgrade",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                ENTITY_A,
                OntologyChangeAction::Update,
                "after upgrade",
                Some(1),
            )],
            500,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.len(), 1);
    drop(reopened);

    let verify_db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let verify_conn = verify_db.connect().unwrap();
    let mut rows = verify_conn
        .query("SELECT version FROM schema_version LIMIT 1", ())
        .await
        .unwrap();
    assert_eq!(
        rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(),
        before_ver
    );
}

#[tokio::test]
async fn ontology_skip_lifecycle_conflict_guards_auto_clear_and_cleanup() {
    let store = TursoStore::open_memory().await.unwrap();
    store
        .create_goal(&goal("pg-1", "Project One"))
        .await
        .unwrap();
    store
        .create_initiative(&initiative("pi-1", Some("pg-1"), "Init One"))
        .await
        .unwrap();
    store
        .create_initiative(&initiative("pi-solo", None, "Solo Init"))
        .await
        .unwrap();

    // Missing scope returns None.
    assert_eq!(
        store
            .set_ontology_skip(
                OntologyChangeScope::Project,
                "pg-missing",
                true,
                "",
                None,
                100
            )
            .await
            .unwrap(),
        None
    );

    // Mark project and standalone initiative as skipped (with trimmed note + actor).
    assert_eq!(
        store
            .set_ontology_skip(
                OntologyChangeScope::Project,
                "pg-1",
                true,
                "  docs only  ",
                Some("alice"),
                200,
            )
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        store
            .set_ontology_skip(
                OntologyChangeScope::Initiative,
                "pi-solo",
                true,
                "",
                Some("bob"),
                210,
            )
            .await
            .unwrap(),
        Some(true)
    );
    let skips = store.list_ontology_skips(None).await.unwrap();
    assert_eq!(skips.len(), 2);
    let proj_skip = store
        .list_ontology_skips(Some((OntologyChangeScope::Project, "pg-1")))
        .await
        .unwrap();
    assert_eq!(proj_skip.len(), 1);
    assert_eq!(proj_skip[0].note, "docs only");
    assert_eq!(proj_skip[0].skipped_by.as_deref(), Some("alice"));

    // Recording a change on a child initiative automatically clears parent project's skip.
    store
        .upsert_ontology_changes(
            OntologyChangeScope::Initiative,
            "pi-1",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                ENTITY_A,
                OntologyChangeAction::Update,
                "child change",
                Some(1),
            )],
            300,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(store
        .list_ontology_skips(Some((OntologyChangeScope::Project, "pg-1")))
        .await
        .unwrap()
        .is_empty());

    // Cannot mark project or child initiative skipped while recorded changes exist.
    let err_proj = store
        .set_ontology_skip(OntologyChangeScope::Project, "pg-1", true, "", None, 310)
        .await
        .unwrap_err();
    assert!(matches!(
        err_proj.downcast_ref::<OntologyChangeError>(),
        Some(OntologyChangeError::Conflict(_))
    ));
    let err_init = store
        .set_ontology_skip(OntologyChangeScope::Initiative, "pi-1", true, "", None, 310)
        .await
        .unwrap_err();
    assert!(matches!(
        err_init.downcast_ref::<OntologyChangeError>(),
        Some(OntologyChangeError::Conflict(_))
    ));

    // Recording directly on a skipped standalone initiative clears its skip.
    store
        .upsert_ontology_changes(
            OntologyChangeScope::Initiative,
            "pi-solo",
            None,
            &[entry(
                OntologyTargetKind::Entity,
                ENTITY_B,
                OntologyChangeAction::Create,
                "now touches ontology",
                Some(1),
            )],
            320,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(store
        .list_ontology_skips(Some((OntologyChangeScope::Initiative, "pi-solo")))
        .await
        .unwrap()
        .is_empty());

    // Unskipping is idempotent; deleting a skipped goal cleans up its skip row while preserving detached child skips.
    store
        .create_goal(&goal("pg-2", "Project Two"))
        .await
        .unwrap();
    store
        .create_initiative(&initiative("pi-2", Some("pg-2"), "Child Two"))
        .await
        .unwrap();
    store
        .set_ontology_skip(OntologyChangeScope::Project, "pg-2", true, "", None, 400)
        .await
        .unwrap();
    store
        .set_ontology_skip(OntologyChangeScope::Initiative, "pi-2", true, "", None, 400)
        .await
        .unwrap();
    assert!(store.delete_goal("pg-2").await.unwrap());
    assert!(store
        .list_ontology_skips(Some((OntologyChangeScope::Project, "pg-2")))
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .list_ontology_skips(Some((OntologyChangeScope::Initiative, "pi-2")))
            .await
            .unwrap()
            .len(),
        1
    );
    // Unskip pi-2 explicitly.
    assert_eq!(
        store
            .set_ontology_skip(
                OntologyChangeScope::Initiative,
                "pi-2",
                false,
                "",
                None,
                410
            )
            .await
            .unwrap(),
        Some(false)
    );
    assert!(store
        .list_ontology_skips(Some((OntologyChangeScope::Initiative, "pi-2")))
        .await
        .unwrap()
        .is_empty());
    // Idempotent second unskip succeeds cleanly.
    assert_eq!(
        store
            .set_ontology_skip(
                OntologyChangeScope::Initiative,
                "pi-2",
                false,
                "",
                None,
                420
            )
            .await
            .unwrap(),
        Some(false)
    );
}

#[tokio::test]
async fn warm_open_installs_missing_ontology_skips_table_without_bumping_schema_version() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("store.db");
    let first = TursoStore::open(&db_path).await.unwrap();
    drop(first);

    let db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    let mut ver_rows = conn
        .query("SELECT version FROM schema_version LIMIT 1", ())
        .await
        .unwrap();
    let before_ver = ver_rows
        .next()
        .await
        .unwrap()
        .unwrap()
        .get::<i64>(0)
        .unwrap();
    drop(ver_rows);
    conn.execute("DROP TABLE IF EXISTS project_ontology_skips", ())
        .await
        .unwrap();
    drop(conn);
    drop(db);

    let reopened = TursoStore::open(&db_path).await.unwrap();
    reopened
        .create_goal(&goal("pg-skip-upg", "Upgraded"))
        .await
        .unwrap();
    assert_eq!(
        reopened
            .set_ontology_skip(
                OntologyChangeScope::Project,
                "pg-skip-upg",
                true,
                "n/a",
                None,
                500
            )
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        reopened
            .list_ontology_skips(Some((OntologyChangeScope::Project, "pg-skip-upg")))
            .await
            .unwrap()
            .len(),
        1
    );
    drop(reopened);

    let verify_db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let verify_conn = verify_db.connect().unwrap();
    let mut rows = verify_conn
        .query("SELECT version FROM schema_version LIMIT 1", ())
        .await
        .unwrap();
    assert_eq!(
        rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(),
        before_ver
    );
}

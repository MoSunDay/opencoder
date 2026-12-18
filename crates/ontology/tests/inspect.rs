mod common;

use common::Fixture;
use opencoder_ontology::AppError;
use serde_json::json;
use uuid::Uuid;

#[tokio::test]
async fn inspect_snapshot_returns_active_and_soft_deleted_records_and_excludes_staged() {
    let fixture = Fixture::new().await;
    let kind = fixture.kind().await;
    let active_entity = fixture.entity(&kind, "Module A").await;
    let deleted_entity = fixture.entity(&kind, "Module B").await;
    let active_id: Uuid = active_entity["id"].as_str().unwrap().parse().unwrap();
    let deleted_id: Uuid = deleted_entity["id"].as_str().unwrap().parse().unwrap();

    let rel_types = fixture
        .ok("GET", "/envs/debug/relationship-types", json!(null))
        .await;
    let depends_id = rel_types["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type_key"] == "depends_on")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let rel = fixture
        .ok(
            "POST",
            "/envs/debug/relationships",
            json!({
                "relationship_type_id": depends_id,
                "source_entity_id": active_id,
                "target_entity_id": deleted_id,
                "description": "module dependency"
            }),
        )
        .await["item"]
        .clone();
    let rel_id: Uuid = rel["id"].as_str().unwrap().parse().unwrap();

    // Soft-delete Module B and the relationship.
    fixture
        .ok(
            "PATCH",
            &format!("/envs/debug/entities/{deleted_id}"),
            json!({"name":"Module B","description":"","is_deleted":true,"expected_revision":1}),
        )
        .await;
    fixture
        .ok(
            "PATCH",
            &format!("/envs/debug/relationships/{rel_id}"),
            json!({"description":"removed","is_deleted":true,"expected_revision":1}),
        )
        .await;

    // Insert a staged (revision=0) placeholder directly to verify inspect_snapshot excludes it.
    let staged_id = Uuid::new_v4();
    let conn = fixture.connection().await;
    conn.execute(
        "INSERT INTO entities(env_num, id, body) VALUES (1, ?1, ?2)",
        turso::params![
            staged_id.to_string(),
            json!({
                "id": staged_id,
                "env_num": 1,
                "entity_type_id": kind,
                "name": "Staged",
                "description": "",
                "data_level": "draft",
                "revision": 0,
                "is_deleted": false
            })
            .to_string()
        ],
    )
    .await
    .unwrap();
    drop(conn);

    let snapshot = fixture.state.inspect_snapshot("debug").await.unwrap();
    assert_eq!(snapshot.env_key, "debug");
    assert!(snapshot
        .entity_types
        .iter()
        .any(|item| item.type_key == "service"));
    assert!(snapshot
        .relationship_types
        .iter()
        .any(|item| item.type_key == "depends_on"));
    assert!(snapshot
        .entities
        .iter()
        .any(|item| item.id == active_id && !item.is_deleted));
    assert!(snapshot
        .entities
        .iter()
        .any(|item| item.id == deleted_id && item.is_deleted && item.revision == 2));
    assert!(!snapshot.entities.iter().any(|item| item.id == staged_id));
    assert!(snapshot
        .relationships
        .iter()
        .any(|item| item.id == rel_id && item.is_deleted && item.revision == 2));
}

#[tokio::test]
async fn inspect_snapshot_rejects_unknown_or_deleted_env() {
    let fixture = Fixture::new().await;
    assert!(matches!(
        fixture.state.inspect_snapshot("missing-env").await,
        Err(AppError::NotFound)
    ));

    fixture
        .ok(
            "POST",
            "/environments",
            json!({"key":"temp_env","name":"Temp","description":""}),
        )
        .await;
    assert_eq!(
        fixture
            .state
            .inspect_snapshot("temp_env")
            .await
            .unwrap()
            .env_key,
        "temp_env"
    );

    fixture
        .ok(
            "PATCH",
            "/environments/temp_env",
            json!({"name":"Temp","description":"","is_deleted":true,"expected_revision":1}),
        )
        .await;
    assert!(matches!(
        fixture.state.inspect_snapshot("temp_env").await,
        Err(AppError::NotFound)
    ));
}

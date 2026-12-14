//! FleetStore Operator registry & execution-operator binding contract tests.

use opencoder_core::fleet::*;
use opencoder_store::fleet::FleetStore;

fn node(id: &str) -> NodeRegistration {
    NodeRegistration {
        protocol_version: PROTOCOL_VERSION,
        id: id.into(),
        name: id.into(),
        version: "0.1.1".into(),
        maintenance_agent_id: "act".into(),
        kinds: vec![ExecutionKind::Operator],
    }
}

fn isolated_op(id: &str, node_id: &str, name: &str, username: &str) -> OperatorSpec {
    OperatorSpec {
        id: id.into(),
        node_id: node_id.into(),
        name: name.into(),
        role: OperatorRole::Isolated,
        linux_username: username.into(),
        uid: Some(1050),
        gid: Some(1050),
        home_dir: format!("/home/{username}"),
        path_grants: vec![PathGrant {
            path: "/srv/shared".into(),
            mode: PathGrantMode::Ro,
        }],
        egress_policy: EgressPolicy::DenyAll,
        enabled: true,
        health_error: None,
        created_at: 100,
        updated_at: 100,
    }
}

#[tokio::test]
async fn register_node_seeds_builtin_root_and_protects_it_from_deletion() {
    let store = FleetStore::open_memory().await.unwrap();
    store.register(&node("node-04")).await.unwrap();
    // Idempotent re-register must not fail or duplicate root.
    store.register(&node("node-04")).await.unwrap();

    let ops = store.list_operators(Some("node-04")).await.unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].id, root_operator_id("node-04"));
    assert_eq!(ops[0].role, OperatorRole::Root);
    assert_eq!(ops[0].linux_username, "root");
    assert_eq!(ops[0].uid, Some(0));

    // Built-in root cannot be deleted.
    assert!(store.delete_operator(&ops[0].id).await.is_err());
    assert!(store.get_operator(&ops[0].id).await.unwrap().is_some());
}

#[tokio::test]
async fn upsert_unique_constraints_ordering_and_delete_isolated_operator() {
    let store = FleetStore::open_memory().await.unwrap();
    store.register(&node("node-04")).await.unwrap();

    let alice = isolated_op("op-alice", "node-04", "alice", "op-alice");
    let bob = isolated_op("op-bob", "node-04", "bob", "op-bob");
    store.upsert_operator(&bob).await.unwrap();
    store.upsert_operator(&alice).await.unwrap();

    // Root sorts first, then alphabetical by name.
    let listed = store.list_operators(Some("node-04")).await.unwrap();
    let names: Vec<&str> = listed.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, vec!["root", "alice", "bob"]);

    // Lookup by (node_id, name) works.
    let by_name = store
        .get_operator_by_name("node-04", "alice")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_name.id, "op-alice");

    // Duplicate name on same node must fail.
    let dup_name = isolated_op("op-alice-2", "node-04", "alice", "op-alice-2");
    assert!(store.upsert_operator(&dup_name).await.is_err());

    // Duplicate linux_username on same node must fail.
    let dup_user = isolated_op("op-alice-3", "node-04", "alice3", "op-alice");
    assert!(store.upsert_operator(&dup_user).await.is_err());

    // Updating existing operator policy succeeds.
    let mut updated = alice.clone();
    updated.egress_policy = EgressPolicy::Full;
    updated.updated_at = 200;
    store.upsert_operator(&updated).await.unwrap();
    assert_eq!(
        store
            .get_operator("op-alice")
            .await
            .unwrap()
            .unwrap()
            .egress_policy,
        EgressPolicy::Full
    );

    // Isolated operator deletes cleanly.
    assert!(store.delete_operator("op-alice").await.unwrap());
    assert!(!store.delete_operator("op-alice").await.unwrap());
    assert!(store.get_operator("op-alice").await.unwrap().is_none());
}

#[tokio::test]
async fn execution_operator_binding_queries_active_count_and_cascade_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("fleet.db");
    let store = FleetStore::open(&db_path).await.unwrap();
    store.register(&node("node-04")).await.unwrap();
    let alice = isolated_op("op-alice", "node-04", "alice", "op-alice");
    store.upsert_operator(&alice).await.unwrap();

    for (id, status, ts) in [
        ("operator-1", ExecutionStatus::Running, 10),
        ("operator-2", ExecutionStatus::Idle, 20),
        ("operator-3", ExecutionStatus::Done, 30),
    ] {
        store
            .put_index(&ExecutionIndex {
                id: id.into(),
                created_at: ts,
                kind: ExecutionKind::Operator,
                node_id: "node-04".into(),
                status,
            })
            .await
            .unwrap();
        store
            .bind_execution_operator(id, "op-alice", "node-04", ts)
            .await
            .unwrap();
    }

    assert_eq!(
        store
            .count_active_executions_for_operator("op-alice")
            .await
            .unwrap(),
        1
    );
    let ops_idx = store
        .indexes_by_operator("op-alice", Some(ExecutionKind::Operator), 10)
        .await
        .unwrap();
    let ids: Vec<&str> = ops_idx.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec!["operator-3", "operator-2", "operator-1"]);

    let map = store
        .execution_operators_map(&["operator-1".into(), "operator-2".into(), "missing".into()])
        .await
        .unwrap();
    assert_eq!(map.get("operator-1").map(String::as_str), Some("op-alice"));
    assert_eq!(map.get("operator-2").map(String::as_str), Some("op-alice"));
    assert!(!map.contains_key("missing"));

    // Deleting a session index cleans execution_operators too.
    assert!(store.delete_session_index("operator-2").await.unwrap());
    assert!(store
        .execution_operator("operator-2")
        .await
        .unwrap()
        .is_none());

    // File-backed reopen preserves all operator & binding rows cleanly.
    drop(store);
    let reopened = FleetStore::open(&db_path).await.unwrap();
    assert_eq!(
        reopened
            .get_operator("op-alice")
            .await
            .unwrap()
            .unwrap()
            .linux_username,
        "op-alice"
    );
    assert_eq!(
        reopened
            .execution_operator("operator-1")
            .await
            .unwrap()
            .as_deref(),
        Some("op-alice")
    );
}

#[tokio::test]
async fn legacy_unbound_sessions_attribute_to_owning_node_root_operator() {
    let dir = tempfile::tempdir().unwrap();
    let store = FleetStore::open(&dir.path().join("fleet.db"))
        .await
        .unwrap();
    store.register(&node("node-04")).await.unwrap();
    store.register(&node("node-02")).await.unwrap();
    let alice = isolated_op("op-alice", "node-04", "alice", "op-alice");
    store.upsert_operator(&alice).await.unwrap();

    // Legacy pre-upgrade session on node-04 without any execution_operator binding.
    store
        .put_index(&ExecutionIndex {
            id: "operator-legacy-n4".into(),
            created_at: 100,
            kind: ExecutionKind::Operator,
            node_id: "node-04".into(),
            status: ExecutionStatus::Idle,
        })
        .await
        .unwrap();
    // Bound session on node-04 owned by alice.
    store
        .put_index(&ExecutionIndex {
            id: "operator-alice-n4".into(),
            created_at: 200,
            kind: ExecutionKind::Operator,
            node_id: "node-04".into(),
            status: ExecutionStatus::Idle,
        })
        .await
        .unwrap();
    store
        .bind_execution_operator("operator-alice-n4", "op-alice", "node-04", 200)
        .await
        .unwrap();

    let n4_root = store
        .indexes_by_operator(
            &root_operator_id("node-04"),
            Some(ExecutionKind::Operator),
            50,
        )
        .await
        .unwrap();
    assert_eq!(
        n4_root.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["operator-legacy-n4"]
    );

    let n2_root = store
        .indexes_by_operator(
            &root_operator_id("node-02"),
            Some(ExecutionKind::Operator),
            50,
        )
        .await
        .unwrap();
    assert!(n2_root.is_empty());

    let alice_rows = store
        .indexes_by_operator("op-alice", Some(ExecutionKind::Operator), 50)
        .await
        .unwrap();
    assert_eq!(
        alice_rows.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["operator-alice-n4"]
    );

    // Deleting a legacy unbound session succeeds without error.
    assert!(store
        .delete_session_index("operator-legacy-n4")
        .await
        .unwrap());
}

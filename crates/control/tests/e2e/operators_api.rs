//! End-to-end coverage for control-plane Operator CRUD, node maintenance relay,
//! active-execution & built-in root guards, offline node 503, and RBAC.

use crate::support::{Harness, TOKEN};
use opencoder_core::fleet::{
    root_operator_id, ExecutionIndex, ExecutionKind, ExecutionStatus, NodeRegistration,
    PROTOCOL_VERSION,
};
use reqwest::Method;
use serde_json::{json, Value};

async fn create_role_token(h: &Harness, name: &str, role: &str) -> String {
    let resp = h
        .req_raw(
            Method::POST,
            "/api/users",
            Some(json!({"name": name, "role": role})),
            Some(TOKEN),
        )
        .await;
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    body["token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn operators_crud_node_relay_guards_and_rollback_on_node_failure() {
    let h = Harness::new().await;

    // 1. Built-in root operator is automatically visible via /api/operators and /api/nodes/:id/operators.
    let (status, body) = h.req(Method::GET, "/api/operators", None).await;
    assert_eq!(status, 200, "{body}");
    let ops = body["operators"].as_array().unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0]["id"], json!(root_operator_id("node-e2e")));
    assert_eq!(ops[0]["role"], json!("root"));
    assert_eq!(ops[0]["node_online"], json!(true));

    // Built-in root cannot be modified or deleted.
    let (status, _) = h
        .req(
            Method::PATCH,
            "/api/nodes/node-e2e/operators/root",
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(status, 400);
    let (status, _) = h
        .req(Method::DELETE, "/api/nodes/node-e2e/operators/root", None)
        .await;
    assert_eq!(status, 400);

    // 2. If node provisioning fails (500), control plane does NOT persist dirty operator state.
    h.node.set_maintenance(
        "operator_provision",
        500,
        json!({"error": "useradd failed"}),
    );
    let (status, body) = h
        .req(
            Method::POST,
            "/api/nodes/node-e2e/operators",
            Some(json!({"name": "alice"})),
        )
        .await;
    assert_eq!(status, 500, "{body}");
    let (_, list_after_fail) = h
        .req(Method::GET, "/api/nodes/node-e2e/operators", None)
        .await;
    assert_eq!(list_after_fail["operators"].as_array().unwrap().len(), 1);

    // 3. Successful provisioning persists UID/GID, home_dir, and rejects duplicates with 409.
    h.node.set_maintenance(
        "operator_provision",
        200,
        json!({"ok": true, "uid": 1055, "gid": 1055, "home_dir": "/home/alice"}),
    );
    let (status, created) = h
        .req(
            Method::POST,
            "/api/nodes/node-e2e/operators",
            Some(json!({
                "name": "alice",
                "path_grants": [{"path": "/srv/repo", "mode": "ro"}],
                "egress_policy": {
                    "mode": "enforced",
                    "l4": {"cidrs": ["10.0.0.0/8"], "ports": [{"start": 443, "end": 443}], "proto": "tcp"},
                    "l7": [{"hosts": ["api.github.com"], "methods": ["GET"], "path_prefixes": ["/repos/"], "protocols": ["http1", "http2"], "tls_mode": "sni_only"}]
                }
            })),
        )
        .await;
    assert_eq!(status, 200, "{created}");
    let op_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["uid"], json!(1055));
    assert_eq!(created["linux_username"], json!("alice"));
    assert_eq!(created["egress_mode"], json!("enforced"));

    // Duplicate name returns 409 before hitting node.
    let (status, _) = h
        .req(
            Method::POST,
            "/api/nodes/node-e2e/operators",
            Some(json!({"name": "alice"})),
        )
        .await;
    assert_eq!(status, 409);

    // 4. PATCH relays operator_update and persists new eBPF policy.
    h.node
        .set_maintenance("operator_update", 200, json!({"ok": true}));
    let (status, patched) = h
        .req(
            Method::PATCH,
            &format!("/api/nodes/node-e2e/operators/{op_id}"),
            Some(json!({"egress_policy": {"mode": "deny_all"}, "enabled": false})),
        )
        .await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["egress_mode"], json!("deny_all"));
    assert_eq!(patched["enabled"], json!(false));

    // 5. Status endpoint relays live node eBPF/UID telemetry.
    h.node.set_maintenance(
        "operator_status",
        200,
        json!({"ok": true, "uid": 1055, "ebpf_attached": true}),
    );
    let (status, st_body) = h
        .req(
            Method::GET,
            &format!("/api/nodes/node-e2e/operators/{op_id}/status"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{st_body}");
    assert_eq!(st_body["ebpf_attached"], json!(true));

    // 6. Active execution blocks deletion with 409.
    h.put_index(
        "operator-live-1",
        ExecutionKind::Operator,
        ExecutionStatus::Running,
    )
    .await;
    h.state
        .fleet
        .bind_execution_operator("operator-live-1", &op_id, "node-e2e", 1)
        .await
        .unwrap();
    let (status, _) = h
        .req(
            Method::DELETE,
            &format!("/api/nodes/node-e2e/operators/{op_id}"),
            None,
        )
        .await;
    assert_eq!(status, 409);

    // Once execution settles, DELETE succeeds and removes operator from FleetStore.
    let mut settled = h
        .state
        .fleet
        .index("operator-live-1")
        .await
        .unwrap()
        .unwrap();
    settled.status = ExecutionStatus::Idle;
    h.state.fleet.put_index(&settled).await.unwrap();
    h.node
        .set_maintenance("operator_delete", 200, json!({"ok": true}));
    let (status, del_body) = h
        .req(
            Method::DELETE,
            &format!("/api/nodes/node-e2e/operators/{op_id}?purge_home=true"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{del_body}");
    assert_eq!(del_body["ok"], json!(true));
    let (status, _) = h
        .req(
            Method::GET,
            &format!("/api/nodes/node-e2e/operators/{op_id}"),
            None,
        )
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn operators_api_enforces_rbac_and_offline_node_503() {
    let h = Harness::new().await;
    let viewer = create_role_token(&h, "v1", "viewer").await;
    let editor = create_role_token(&h, "e1", "editor").await;

    for tok in [&viewer, &editor] {
        let r = h
            .req_raw(Method::GET, "/api/operators", None, Some(tok))
            .await;
        assert_eq!(r.status(), 200);
        let r = h
            .req_raw(
                Method::POST,
                "/api/nodes/node-e2e/operators",
                Some(json!({"name": "bob"})),
                Some(tok),
            )
            .await;
        assert_eq!(r.status(), 403);
        let r = h
            .req_raw(
                Method::DELETE,
                "/api/nodes/node-e2e/operators/root",
                None,
                Some(tok),
            )
            .await;
        assert_eq!(r.status(), 403);
    }

    // Registered offline node answers 503 on provisioning without saving anything.
    h.state
        .fleet
        .register(&NodeRegistration {
            protocol_version: PROTOCOL_VERSION,
            id: "node-offline".into(),
            name: "node-offline".into(),
            version: "0.1.1".into(),
            maintenance_agent_id: "act".into(),
            kinds: vec![ExecutionKind::Operator],
        })
        .await
        .unwrap();
    let (status, _) = h
        .req(
            Method::POST,
            "/api/nodes/node-offline/operators",
            Some(json!({"name": "bob"})),
        )
        .await;
    assert_eq!(status, 503);
}

#[tokio::test]
async fn session_create_and_dialog_lists_bind_and_filter_by_operator_id() {
    let h = Harness::new().await;
    let editor = create_role_token(&h, "e2", "editor").await;

    // Provision isolated operator `alice` on node-e2e.
    h.node.set_maintenance(
        "operator_provision",
        200,
        json!({"ok": true, "uid": 1088, "gid": 1088, "home_dir": "/home/alice"}),
    );
    let (status, alice) = h
        .req(
            Method::POST,
            "/api/nodes/node-e2e/operators",
            Some(json!({"name": "alice"})),
        )
        .await;
    assert_eq!(status, 200, "{alice}");
    let alice_id = alice["id"].as_str().unwrap().to_owned();
    let root_id = root_operator_id("node-e2e");

    // 1. Cross-node mismatch fails with 400.
    let (status, _) = h
        .req(
            Method::POST,
            "/api/sessions",
            Some(json!({"node_id": "node-other", "operator_id": alice_id, "prompt": "hi"})),
        )
        .await;
    assert_eq!(status, 400);

    // 2. Editor cannot launch root Operator session (403), but CAN launch isolated Operator session (200).
    let r = h
        .req_raw(
            Method::POST,
            "/api/sessions",
            Some(json!({"operator_id": root_id, "prompt": "whoami"})),
            Some(&editor),
        )
        .await;
    assert_eq!(r.status(), 403);

    let r = h
        .req_raw(
            Method::POST,
            "/api/sessions",
            Some(json!({"operator_id": alice_id, "prompt": "hello alice"})),
            Some(&editor),
        )
        .await;
    assert_eq!(r.status(), 200);
    let s_alice: Value = r.json().await.unwrap();
    let s_alice_id = s_alice["id"].as_str().unwrap().to_owned();
    assert_eq!(s_alice["operator_id"], json!(alice_id));

    // Frozen Assignment must contain the full OperatorSpec.
    let frozen = h
        .state
        .fleet
        .assignment(&s_alice_id)
        .await
        .unwrap()
        .unwrap();
    let frozen_spec = frozen.operator_spec().unwrap().unwrap();
    assert_eq!(frozen_spec.id, alice_id);
    assert_eq!(frozen_spec.uid, Some(1088));

    // 3. Admin can launch root Operator session.
    let (status, s_root) = h
        .req(
            Method::POST,
            "/api/sessions",
            Some(json!({"operator_id": root_id, "prompt": "root check"})),
        )
        .await;
    assert_eq!(status, 200, "{s_root}");
    let s_root_id = s_root["id"].as_str().unwrap().to_owned();
    assert_eq!(s_root["operator_id"], json!(root_id));

    // 4. Filter GET /api/sessions and GET /api/nodes/:node/dialogs by operator_id.
    h.node.set_command(
        &s_alice_id,
        "summary",
        200,
        json!({"id": s_alice_id, "title": "alice chat"}),
    );
    h.node.set_command(
        &s_root_id,
        "summary",
        200,
        json!({"id": s_root_id, "title": "root chat"}),
    );

    let (status, filtered) = h
        .req(
            Method::GET,
            &format!("/api/nodes/node-e2e/dialogs?operator_id={alice_id}"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{filtered}");
    let dialogs = filtered["dialogs"].as_array().unwrap();
    assert_eq!(dialogs.len(), 1);
    assert_eq!(dialogs[0]["session_id"], json!(s_alice_id));
    assert_eq!(dialogs[0]["operator_id"], json!(alice_id));

    // Filter by node-scoped name `root` also works.
    let (status, root_dialogs) = h
        .req(
            Method::GET,
            "/api/nodes/node-e2e/dialogs?operator_id=root",
            None,
        )
        .await;
    assert_eq!(status, 200, "{root_dialogs}");
    let r_list = root_dialogs["dialogs"].as_array().unwrap();
    assert_eq!(r_list.len(), 1);
    assert_eq!(r_list[0]["session_id"], json!(s_root_id));
    assert_eq!(r_list[0]["operator_id"], json!(root_id));

    // 5. Disabled operator rejects new session with 409.
    h.node
        .set_maintenance("operator_update", 200, json!({"ok": true}));
    let (status, _) = h
        .req(
            Method::PATCH,
            &format!("/api/nodes/node-e2e/operators/{alice_id}"),
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(status, 200);
    let (status, _) = h
        .req(
            Method::POST,
            "/api/sessions",
            Some(json!({"operator_id": alice_id, "prompt": "blocked"})),
        )
        .await;
    assert_eq!(status, 409);
}

#[tokio::test]
async fn legacy_unbound_sessions_visible_and_deletable_under_root_operator() {
    let h = Harness::new().await;
    let root_id = root_operator_id("node-e2e");

    // Seed a legacy pre-upgrade session index with NO execution_operator binding.
    let legacy_sid = "operator-legacy-e2e-001";
    h.state
        .fleet
        .put_index(&ExecutionIndex {
            id: legacy_sid.into(),
            created_at: 1_000,
            kind: ExecutionKind::Operator,
            node_id: "node-e2e".into(),
            status: ExecutionStatus::Idle,
        })
        .await
        .unwrap();
    h.node.set_command(
        legacy_sid,
        "summary",
        200,
        json!({"id": legacy_sid, "title": "legacy pre-upgrade chat"}),
    );

    // Create a custom isolated developer Operator and bind a new session to it.
    h.node.set_maintenance(
        "operator_provision",
        200,
        json!({"uid": 1101, "gid": 1101, "home_dir": "/home/dev-e2e"}),
    );
    let (status, dev) = h
        .req(
            Method::POST,
            "/api/nodes/node-e2e/operators",
            Some(json!({
                "name": "developer",
                "linux_username": "dev-e2e",
                "path_grants": [{"path": "/data", "mode": "rw"}],
                "egress_policy": {"mode": "full"}
            })),
        )
        .await;
    assert_eq!(status, 200, "{dev}");
    let dev_id = dev["id"].as_str().unwrap().to_owned();

    let (status, s_dev) = h
        .req(
            Method::POST,
            "/api/sessions",
            Some(json!({"operator_id": dev_id, "prompt": "dev check"})),
        )
        .await;
    assert_eq!(status, 200, "{s_dev}");
    let dev_sid = s_dev["id"].as_str().unwrap().to_owned();
    h.node.set_command(
        &dev_sid,
        "summary",
        200,
        json!({"id": dev_sid, "title": "developer chat"}),
    );

    // 1. Filtering by built-in root Operator includes the legacy unbound session,
    //    and strictly excludes developer's session.
    let (status, root_sessions) = h
        .req(
            Method::GET,
            &format!("/api/sessions?operator_id={root_id}"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{root_sessions}");
    let root_ids: Vec<&str> = root_sessions["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["id"].as_str())
        .collect();
    assert!(
        root_ids.contains(&legacy_sid),
        "missing legacy session: {root_ids:?}"
    );
    assert!(
        !root_ids.contains(&dev_sid.as_str()),
        "dev session leaked into root: {root_ids:?}"
    );

    // 2. Filtering by developer Operator strictly excludes the legacy unbound session.
    let (status, dev_dialogs) = h
        .req(
            Method::GET,
            &format!("/api/nodes/node-e2e/dialogs?operator_id={dev_id}"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{dev_dialogs}");
    let dev_ids: Vec<&str> = dev_dialogs["dialogs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["session_id"].as_str())
        .collect();
    assert_eq!(dev_ids, vec![dev_sid.as_str()]);

    // 3. Deleting the legacy unbound session succeeds cleanly without 500.
    h.node
        .set_command(legacy_sid, "http", 200, json!({"deleted": true}));
    let (status, _) = h
        .req(Method::DELETE, &format!("/api/sessions/{legacy_sid}"), None)
        .await;
    assert_eq!(status, 200);
    let (status, after) = h
        .req(
            Method::GET,
            &format!("/api/sessions?operator_id={root_id}"),
            None,
        )
        .await;
    assert_eq!(status, 200);
    assert!(after["sessions"].as_array().unwrap().is_empty());
}

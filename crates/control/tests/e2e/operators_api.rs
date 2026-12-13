//! End-to-end coverage for control-plane Operator CRUD, node maintenance relay,
//! active-execution & built-in root guards, offline node 503, and RBAC.

use crate::support::{Harness, TOKEN};
use opencoder_core::fleet::{
    root_operator_id, ExecutionKind, ExecutionStatus, NodeRegistration, PROTOCOL_VERSION,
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
    h.node
        .set_maintenance("operator_provision", 500, json!({"error": "useradd failed"}));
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
        json!({"ok": true, "uid": 1055, "gid": 1055, "home_dir": "/home/op-alice"}),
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
    assert_eq!(created["linux_username"], json!("op-alice"));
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
    h.put_index("operator-live-1", ExecutionKind::Operator, ExecutionStatus::Running)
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
    let mut settled = h.state.fleet.index("operator-live-1").await.unwrap().unwrap();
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

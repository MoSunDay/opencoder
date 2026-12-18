mod setup;

use crate::support::Harness;
use reqwest::Method;
use serde_json::{json, Value};
use setup::seed_world;
use uuid::Uuid;

#[tokio::test]
async fn project_ontology_changes_conflicts_drift_permissions_and_cleanup() {
    let h = Harness::new().await;
    let w = seed_world(&h).await;

    for (path, body, expected) in [
        (
            format!("/api/project/goals/{}/ontology-changes", w.g1),
            json!({"target_kind":"entity","target_id":"bad-id","action":"update"}),
            400,
        ),
        (
            format!("/api/project/goals/{}/ontology-changes", w.g1),
            json!({"target_kind":"entity","target_id":Uuid::new_v4(),"action":"update"}),
            404,
        ),
        (
            "/api/project/goals/pg-missing/ontology-changes".into(),
            json!({"target_kind":"entity","target_id":w.entity_a,"action":"update"}),
            404,
        ),
        (
            format!("/api/project/goals/{}/ontology-changes", w.g1),
            json!({"items":[]}),
            400,
        ),
    ] {
        assert_eq!(h.req(Method::POST, &path, Some(body)).await.0, expected);
    }

    let g1_path = format!("/api/project/goals/{}/ontology-changes", w.g1);
    let viewer_write = h
        .req_raw(
            Method::POST,
            &g1_path,
            Some(json!({"target_kind":"entity","target_id":w.entity_a,"action":"update"})),
            Some(&w.viewer_token),
        )
        .await;
    assert_eq!(viewer_write.status(), 403);

    let ed_write = h
        .req_raw(
            Method::POST,
            &g1_path,
            Some(json!({
                "items": [
                    {"target_kind":"entity","target_id":w.entity_a,"action":"update","note":"adjust component A"},
                    {"target_kind":"relationship","target_id":w.rel_ab,"action":"delete","note":"remove dep"}
                ]
            })),
            Some(&w.editor_token),
        )
        .await;
    assert_eq!(ed_write.status(), 200);
    let g1_initial: Value = ed_write.json().await.unwrap();
    assert_eq!(g1_initial["recorded"], true);
    assert_eq!(g1_initial["summary"]["entity_count"], 1);
    assert_eq!(g1_initial["summary"]["relationship_count"], 1);
    assert_eq!(g1_initial["entities"][0]["change"]["recorded_by"], "ed");
    assert_eq!(g1_initial["entities"][0]["resolved"]["name"], "Component A");

    for (path, body) in [
        (
            format!("/api/project/initiatives/{}/ontology-changes", w.i1),
            json!({"target_kind":"entity","target_id":w.entity_a,"action":"update","note":"sub work"}),
        ),
        (
            format!("/api/project/initiatives/{}/ontology-changes", w.i2),
            json!({"target_kind":"entity","target_id":w.entity_a,"action":"delete","note":"remove A"}),
        ),
        (
            format!("/api/project/initiatives/{}/ontology-changes", w.i3),
            json!({
                "items": [
                    {"target_kind":"entity","target_id":w.entity_b,"action":"update","note":"update B"},
                    {"target_kind":"relationship","target_id":w.rel_ab,"action":"update","note":"change dep"}
                ]
            }),
        ),
        (
            format!("/api/project/goals/{}/ontology-changes", w.g2),
            json!({"target_kind":"entity","target_id":w.root_dir,"action":"update"}),
        ),
        (
            format!("/api/project/goals/{}/ontology-changes", w.g_arch),
            json!({"target_kind":"entity","target_id":w.entity_a,"action":"update"}),
        ),
    ] {
        assert_eq!(h.req(Method::POST, &path, Some(body)).await.0, 200);
    }

    let g1_view: Value = h
        .req_raw(Method::GET, &g1_path, None, Some(&w.viewer_token))
        .await
        .json()
        .await
        .unwrap();
    let conflicts = g1_view["conflicts"].as_array().unwrap();
    assert!(conflicts
        .iter()
        .any(|c| c["kind"] == "entity_overlap" && c["relation_scope"] == "intra_project"));
    assert!(conflicts
        .iter()
        .any(|c| c["kind"] == "relationship_overlap" && c["relation_scope"] == "cross_project"));
    assert!(conflicts
        .iter()
        .any(|c| c["kind"] == "entity_relationship_coupling"
            && c["relation_scope"] == "cross_project"));
    assert!(conflicts
        .iter()
        .any(|c| c["kind"] == "adjacent_dependency" && c["via_relationship"]["id"] == w.rel_ab));
    assert!(!conflicts
        .iter()
        .any(|c| c["remote"]["scope_id"] == w.g_arch));
    assert!(!conflicts
        .iter()
        .any(|c| c["remote"]["target_id"] == w.root_dir));

    let (_, g1_arch) = h
        .req(
            Method::GET,
            &format!("{g1_path}?include_archived=true&include_adjacent=false"),
            None,
        )
        .await;
    let arch_conflicts = g1_arch["conflicts"].as_array().unwrap();
    assert!(arch_conflicts
        .iter()
        .any(|c| c["remote"]["scope_id"] == w.g_arch));
    assert!(!arch_conflicts
        .iter()
        .any(|c| c["kind"] == "adjacent_dependency"));

    let (st, ov) = h.req(Method::GET, "/api/project/overview", None).await;
    assert_eq!(st, 200);
    let ov_g1 = ov["goals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == w.g1)
        .unwrap();
    assert_eq!(ov_g1["ontology_summary"]["recorded"], true);
    assert_eq!(ov_g1["ontology_summary"]["has_conflicts"], true);
    assert_eq!(ov_g1["ontology_summary"]["entity_count"], 1);
    assert_eq!(ov_g1["ontology_summary"]["relationship_count"], 1);

    let global_resp = h
        .req_raw(
            Method::GET,
            "/api/project/ontology-conflicts",
            None,
            Some(&w.viewer_token),
        )
        .await;
    assert_eq!(global_resp.status(), 200);
    let global: Value = global_resp.json().await.unwrap();
    assert!(global["summary"]["total_conflicts"].as_u64().unwrap() >= 4);

    let preflight_resp = h
        .req_raw(
            Method::POST,
            "/api/project/ontology-conflicts/check",
            Some(json!({
                "items": [{"target_kind":"entity","target_id":w.entity_a,"action":"update"}]
            })),
            Some(&w.viewer_token),
        )
        .await;
    assert_eq!(preflight_resp.status(), 200);
    let preflight: Value = preflight_resp.json().await.unwrap();
    assert!(preflight["summary"]["high_conflicts"].as_u64().unwrap() >= 1);

    assert_eq!(
        h.req(
            Method::PATCH,
            &format!("/api/ontology/envs/debug/entities/{}", w.entity_b),
            Some(json!({"name":"Component B","description":"","is_deleted":true,"expected_revision":1})),
        )
        .await
        .0,
        200
    );
    let (_, i3_after) = h
        .req(
            Method::GET,
            &format!("/api/project/initiatives/{}/ontology-changes", w.i3),
            None,
        )
        .await;
    assert_eq!(i3_after["entities"][0]["resolved"]["status"], "deleted");
    assert_eq!(
        i3_after["entities"][0]["resolved"]["revision_drifted"],
        true
    );
    assert_eq!(i3_after["summary"]["drifted_count"], 1);
    assert_eq!(i3_after["summary"]["missing_or_deleted_count"], 1);

    let direct_change_id = g1_initial["entities"][0]["change"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let del_path = format!("{g1_path}/{direct_change_id}");
    assert_eq!(
        h.req_raw(Method::DELETE, &del_path, None, Some(&w.viewer_token))
            .await
            .status(),
        403
    );
    assert_eq!(
        h.req_raw(Method::DELETE, &del_path, None, Some(&w.editor_token))
            .await
            .status(),
        200
    );
    assert_eq!(
        h.req(
            Method::DELETE,
            &format!("/api/project/goals/{}", w.g1),
            None
        )
        .await
        .0,
        200
    );
    let (st, i1_after) = h
        .req(
            Method::GET,
            &format!("/api/project/initiatives/{}/ontology-changes", w.i1),
            None,
        )
        .await;
    assert_eq!(st, 200);
    assert_eq!(i1_after["recorded"], true);
    assert_eq!(i1_after["entities"].as_array().unwrap().len(), 1);
}

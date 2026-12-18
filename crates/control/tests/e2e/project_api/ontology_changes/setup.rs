use crate::support::Harness;
use reqwest::Method;
use serde_json::json;
use uuid::Uuid;

pub(super) struct SeededWorld {
    pub editor_token: String,
    pub viewer_token: String,
    pub entity_a: String,
    pub entity_b: String,
    pub root_dir: String,
    pub rel_ab: String,
    pub g1: String,
    pub g2: String,
    pub g_arch: String,
    pub i1: String,
    pub i2: String,
    pub i3: String,
}

async fn create_entity(h: &Harness, kind: &str, name: &str) -> String {
    let (status, body) = h
        .req(
            Method::POST,
            "/api/ontology/envs/debug/entities",
            Some(json!({
                "request_id": Uuid::new_v4(),
                "entity_type_id": kind,
                "name": name,
                "source": "# src",
                "ext": "# ext",
                "attributes": {}
            })),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    body["item"]["id"].as_str().unwrap().to_owned()
}

pub(super) async fn seed_world(h: &Harness) -> SeededWorld {
    let (st, editor_resp) = h
        .req(
            Method::POST,
            "/api/users",
            Some(json!({"name":"ed","role":"editor"})),
        )
        .await;
    assert_eq!(st, 200, "{editor_resp}");
    let editor_token = editor_resp["token"].as_str().unwrap().to_owned();

    let (st, viewer_resp) = h
        .req(
            Method::POST,
            "/api/users",
            Some(json!({"name":"vw","role":"viewer"})),
        )
        .await;
    assert_eq!(st, 200, "{viewer_resp}");
    let viewer_token = viewer_resp["token"].as_str().unwrap().to_owned();

    let (st, kind_resp) = h
        .req(
            Method::POST,
            "/api/ontology/envs/debug/entity-types",
            Some(json!({"key":"component","name":"组件"})),
        )
        .await;
    assert_eq!(st, 200, "{kind_resp}");
    let kind_id = kind_resp["item"]["id"].as_str().unwrap().to_owned();
    let entity_a = create_entity(h, &kind_id, "Component A").await;
    let entity_b = create_entity(h, &kind_id, "Component B").await;

    let (st, rel_types) = h
        .req(
            Method::GET,
            "/api/ontology/envs/debug/relationship-types",
            None,
        )
        .await;
    assert_eq!(st, 200, "{rel_types}");
    let find_rel = |key: &str| {
        rel_types["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["type_key"] == key)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let depends_type = find_rel("depends_on");
    let belongs_type = find_rel("belongs_to");

    let (st, dir_tree) = h
        .req(
            Method::GET,
            "/api/ontology/envs/debug/directories/tree",
            None,
        )
        .await;
    assert_eq!(st, 200, "{dir_tree}");
    let root_dir = dir_tree["root_id"].as_str().unwrap().to_owned();

    let (st, rel_ab_resp) = h
        .req(
            Method::POST,
            "/api/ontology/envs/debug/relationships",
            Some(json!({
                "relationship_type_id": depends_type,
                "source_entity_id": entity_a,
                "target_entity_id": entity_b,
                "description": "A depends on B"
            })),
        )
        .await;
    assert_eq!(st, 200, "{rel_ab_resp}");
    let rel_ab = rel_ab_resp["item"]["id"].as_str().unwrap().to_owned();

    let (st, dir_rel_resp) = h
        .req(
            Method::POST,
            "/api/ontology/envs/debug/relationships",
            Some(json!({
                "relationship_type_id": belongs_type,
                "source_entity_id": entity_a,
                "target_entity_id": root_dir,
                "description": "mounted in root"
            })),
        )
        .await;
    assert_eq!(st, 200, "{dir_rel_resp}");

    let post_id = |path: String, body: serde_json::Value| async move {
        let (st, resp) = h.req(Method::POST, &path, Some(body)).await;
        assert_eq!(st, 200, "{resp}");
        resp["id"].as_str().unwrap().to_owned()
    };
    let g1 = post_id("/api/project/goals".into(), json!({"title":"Project One"})).await;
    let g2 = post_id("/api/project/goals".into(), json!({"title":"Project Two"})).await;
    let g_arch = post_id(
        "/api/project/goals".into(),
        json!({"title":"Archived Project"}),
    )
    .await;
    assert_eq!(
        h.req(
            Method::PATCH,
            &format!("/api/project/goals/{g_arch}"),
            Some(json!({"status":"archived"})),
        )
        .await
        .0,
        200
    );
    let i1 = post_id(
        "/api/project/initiatives".into(),
        json!({"goal_id": g1, "title": "Init 1A"}),
    )
    .await;
    let i2 = post_id(
        "/api/project/initiatives".into(),
        json!({"goal_id": g1, "title": "Init 1B"}),
    )
    .await;
    let i3 = post_id(
        "/api/project/initiatives".into(),
        json!({"goal_id": g2, "title": "Init 2A"}),
    )
    .await;

    SeededWorld {
        editor_token,
        viewer_token,
        entity_a,
        entity_b,
        root_dir,
        rel_ab,
        g1,
        g2,
        g_arch,
        i1,
        i2,
        i3,
    }
}

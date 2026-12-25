//! Full HTTP E2E equivalence, write-invalidation, ETag/304, and 5,000-node / 15,000-edge
//! `--release` A/B benchmark for `GET /envs/:env/graph`.

use std::time::Instant;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use opencoder_ontology::{
    router, AppState, DataLevel, Entity, EntityType, Relationship, RelationshipType,
};
use tower::ServiceExt;
use turso::params;
use uuid::Uuid;

const ENTITIES: usize = 5_000;
const RELATIONSHIPS: usize = 15_000;

fn det_uuid(kind: u128, item: usize) -> Uuid {
    Uuid::from_u128((kind << 96) | (item as u128 + 1))
}

async fn seed_graph(db_path: &std::path::Path) -> (Uuid, Uuid, Uuid, Uuid) {
    let db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    let now = "2026-12-24T00:00:00Z";
    conn.execute("BEGIN IMMEDIATE", ()).await.unwrap();

    let env_body = serde_json::json!({
        "env_num": 1, "env_key": "debug", "name": "debug", "description": "",
        "initialization_status": "ready", "is_deleted": false, "revision": 1,
        "created_at": now, "updated_at": now,
    })
    .to_string();
    conn.execute(
        "INSERT OR REPLACE INTO environments(env_num, env_key, body) VALUES (1, 'debug', ?1)",
        params![env_body.as_str()],
    )
    .await
    .unwrap();

    let et_a = det_uuid(1, 0);
    let et_b = det_uuid(1, 1);
    for (et, key, name) in [(et_a, "service", "Service"), (et_b, "db", "Database")] {
        let body = serde_json::to_string(&EntityType {
            id: et,
            env_num: 1,
            type_key: key.into(),
            name: name.into(),
            description: name.into(),
            is_system: false,
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let id_s = et.to_string();
        conn.execute(
            "INSERT OR REPLACE INTO entity_types(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }

    let rt_a = det_uuid(2, 0);
    let rt_b = det_uuid(2, 1);
    for (rt, key, name) in [(rt_a, "calls", "Calls"), (rt_b, "reads", "Reads")] {
        let body = serde_json::to_string(&RelationshipType {
            id: rt,
            env_num: 1,
            type_key: key.into(),
            name: name.into(),
            description: name.into(),
            is_directory_membership: false,
            is_system: false,
            source_entity_type_id: None,
            target_entity_type_ids: vec![],
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let id_s = rt.to_string();
        conn.execute(
            "INSERT OR REPLACE INTO relationship_types(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }

    for e in 0..ENTITIES {
        let id = det_uuid(3, e);
        let body = serde_json::to_string(&Entity {
            id,
            env_num: 1,
            entity_type_id: if e % 4 == 0 { et_b } else { et_a },
            name: format!("Node #{e:05}"),
            description: format!("Graph entity node #{e:05}"),
            data_level: DataLevel::Verified,
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let id_s = id.to_string();
        conn.execute(
            "INSERT INTO entities(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }

    for r in 0..RELATIONSHIPS {
        let id = det_uuid(4, r);
        let src = det_uuid(3, r % ENTITIES);
        let offset = (r / ENTITIES) + 1;
        let dst = det_uuid(3, (r % ENTITIES + offset * 7) % ENTITIES);
        let body = serde_json::to_string(&Relationship {
            id,
            env_num: 1,
            relationship_type_id: if r % 2 == 0 { rt_a } else { rt_b },
            source_entity_id: src,
            target_entity_id: dst,
            description: "edge".into(),
            revision: 1,
            is_deleted: false,
            is_pinned: r % 5 == 0,
        })
        .unwrap();
        let id_s = id.to_string();
        conn.execute(
            "INSERT INTO relationships(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }
    conn.execute("COMMIT", ()).await.unwrap();
    (det_uuid(3, 123), et_a, rt_a, rt_b)
}

async fn get_graph(
    app: &axum::Router,
    uri: &str,
    inm: Option<&str>,
) -> (StatusCode, Option<String>, Vec<u8>) {
    let mut builder = Request::builder().method("GET").uri(uri);
    if let Some(tag) = inm {
        builder = builder.header(header::IF_NONE_MATCH, tag);
    }
    let resp = app
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let etag = resp
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, etag, bytes)
}

#[tokio::test]
async fn graph_cache_etag_invalidation_and_ab_benchmark() {
    let dir = if std::path::Path::new("/dev/shm").is_dir() {
        tempfile::tempdir_in("/dev/shm").unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let db_path = dir.path().join("ontology_graph.db");
    let files_dir = dir.path().join("files");
    std::fs::create_dir_all(&files_dir).unwrap();
    let state = AppState::open(&db_path, &files_dir).await.unwrap();
    let (center, et_a, rt_a, _rt_b) = seed_graph(&db_path).await;
    let app = router(state.clone());

    let uri = format!(
        "/envs/debug/graph?center={center}&upstream_depth=2&downstream_depth=2&entity_type_id={et_a}"
    );

    // 1. Cold full-DB baseline (fresh cache per call)
    let cold_iters = 3u32;
    let mut cold_total_ms = 0.0;
    let mut first_etag = String::new();
    let mut baseline_json = serde_json::Value::Null;
    for _ in 0..cold_iters {
        let fresh_state = AppState::open(&db_path, &files_dir).await.unwrap();
        let fresh_app = router(fresh_state.clone());
        let t0 = Instant::now();
        let (st, etag, body) = get_graph(&fresh_app, &uri, None).await;
        cold_total_ms += t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(st, StatusCode::OK);
        first_etag = etag.expect("ETag header required");
        baseline_json = serde_json::from_slice(&body).unwrap();
        fresh_state.drained().await;
    }
    let cold_ms = cold_total_ms / cold_iters as f64;
    let node_count = baseline_json["nodes"].as_array().unwrap().len();
    assert!(
        node_count > 1 && node_count < 200,
        "unexpected subgraph size: {node_count}"
    );

    // 2. Populate shared `app` cache and verify identical response & ETag
    let (st, warm_etag, body) = get_graph(&app, &uri, None).await;
    assert_eq!(st, StatusCode::OK);
    let warm_etag = warm_etag.expect("ETag header");
    assert_eq!(warm_etag, first_etag);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        baseline_json
    );

    // 3. Warm 200 OK local BFS queries across varying centers
    let warm_iters = 100u32;
    let t0 = Instant::now();
    for iter in 0..warm_iters {
        let c = det_uuid(3, 100 + (iter as usize % 50));
        let q = format!(
            "/envs/debug/graph?center={c}&upstream_depth=2&downstream_depth=2&relationship_type_id={rt_a}"
        );
        let (st, etag, body) = get_graph(&app, &q, None).await;
        assert_eq!(st, StatusCode::OK);
        assert!(etag.is_some());
        assert!(!body.is_empty());
    }
    let warm_200_ms = t0.elapsed().as_secs_f64() * 1000.0 / warm_iters as f64;

    // 4. 304 Not Modified latency with If-None-Match
    let nm_iters = 100u32;
    let t0 = Instant::now();
    for _ in 0..nm_iters {
        let (st, etag, body) = get_graph(&app, &uri, Some(&warm_etag)).await;
        assert_eq!(st, StatusCode::NOT_MODIFIED);
        assert_eq!(etag.as_deref(), Some(warm_etag.as_str()));
        assert!(body.is_empty());
    }
    let not_modified_304_ms = t0.elapsed().as_secs_f64() * 1000.0 / nm_iters as f64;

    // 5. Mutate entity via HTTP PATCH -> verify immediate invalidation, rotated ETag, fresh body!
    let patch_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(format!("/envs/debug/entities/{center}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "name": "Node #00123 Updated",
                        "description": "updated after cache",
                        "is_deleted": false,
                        "expected_revision": 1
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(patch_resp.status(), StatusCode::OK);

    let (st_after, new_etag, after_body) = get_graph(&app, &uri, Some(&warm_etag)).await;
    assert_eq!(st_after, StatusCode::OK);
    let new_etag = new_etag.expect("new ETag after mutation");
    assert_ne!(
        new_etag, warm_etag,
        "ETag must rotate immediately after write"
    );
    let after_json: serde_json::Value = serde_json::from_slice(&after_body).unwrap();
    let updated_node = after_json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"].as_str() == Some(&center.to_string()))
        .unwrap();
    assert_eq!(updated_node["name"], "Node #00123 Updated");

    let warm_speedup = cold_ms / warm_200_ms.max(1e-6);
    let nm_speedup = cold_ms / not_modified_304_ms.max(1e-6);
    let bench = serde_json::json!({
        "dataset": {
            "entities": ENTITIES,
            "relationships": RELATIONSHIPS,
            "sample_visible_nodes": node_count,
        },
        "cold_full_load_ms": (cold_ms * 1000.0).round() / 1000.0,
        "warm_200_local_bfs_ms": (warm_200_ms * 1000.0).round() / 1000.0,
        "not_modified_304_ms": (not_modified_304_ms * 1000.0).round() / 1000.0,
        "warm_200_speedup": (warm_speedup * 100.0).round() / 100.0,
        "not_modified_304_speedup": (nm_speedup * 100.0).round() / 100.0,
    });
    println!("BENCH_JSON:{bench}");

    let min_warm = if cfg!(debug_assertions) { 10.0 } else { 30.0 };
    assert!(
        warm_speedup >= min_warm,
        "warm 200 graph speedup {warm_speedup:.2}x < {min_warm}x (cold={cold_ms:.3}ms warm={warm_200_ms:.3}ms)"
    );
    if !cfg!(debug_assertions) {
        assert!(
            not_modified_304_ms < 0.5,
            "304 latency {not_modified_304_ms:.3}ms >= 0.5ms"
        );
    }
    state.drained().await;
}

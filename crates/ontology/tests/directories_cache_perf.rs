//! Full HTTP E2E equivalence, write-invalidation (create/move/delete), ETag/304,
//! and 5,000-entity / 15,000-relationship `--release` A/B benchmark for
//! `GET /envs/:env/directories/tree` (14-1).

use std::time::Instant;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use opencoder_ontology::{
    router, AppState, DataLevel, Entity, EntityType, Relationship, RelationshipType,
};
use serde_json::{json, Value};
use tower::ServiceExt;
use turso::params;
use uuid::Uuid;

const DIRECTORY_TYPE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001);
const BELONGS_TO: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0010);
const ROOT_DIRECTORY: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0002);

const ENTITIES: usize = 5_000;
const DIRECTORIES: usize = 40;
const RELATIONSHIPS: usize = 15_000;

fn det_uuid(kind: u128, item: usize) -> Uuid {
    Uuid::from_u128((kind << 96) | (item as u128 + 1))
}

async fn seed_env(db_path: &std::path::Path) {
    let db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    let now = "2026-12-25T00:00:00Z";
    conn.execute("BEGIN IMMEDIATE", ()).await.unwrap();

    let env_body = json!({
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

    let svc_type = det_uuid(1, 0);
    for (et, key, name, sys) in [
        (DIRECTORY_TYPE, "directory", "Directory", true),
        (svc_type, "service", "Service", false),
    ] {
        let body = serde_json::to_string(&EntityType {
            id: et,
            env_num: 1,
            type_key: key.into(),
            name: name.into(),
            description: name.into(),
            is_system: sys,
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

    let calls_rt = det_uuid(2, 0);
    for (rt, key, name, is_dir) in [
        (BELONGS_TO, "belongs_to", "BelongsTo", true),
        (calls_rt, "calls", "Calls", false),
    ] {
        let body = serde_json::to_string(&RelationshipType {
            id: rt,
            env_num: 1,
            type_key: key.into(),
            name: name.into(),
            description: name.into(),
            is_directory_membership: is_dir,
            is_system: is_dir,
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

    let mut dir_ids = Vec::with_capacity(DIRECTORIES);
    dir_ids.push(ROOT_DIRECTORY);
    for d in 1..DIRECTORIES {
        dir_ids.push(det_uuid(3, d));
    }
    for (idx, &id) in dir_ids.iter().enumerate() {
        let body = serde_json::to_string(&Entity {
            id,
            env_num: 1,
            entity_type_id: DIRECTORY_TYPE,
            name: if idx == 0 {
                "Root".into()
            } else {
                format!("Dir-{idx:02}")
            },
            description: format!("Directory {idx}"),
            data_level: DataLevel::default(),
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let id_s = id.to_string();
        conn.execute(
            "INSERT OR REPLACE INTO entities(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }

    let mut svc_ids = Vec::with_capacity(ENTITIES - DIRECTORIES);
    for i in 0..(ENTITIES - DIRECTORIES) {
        let id = det_uuid(4, i);
        svc_ids.push(id);
        let body = serde_json::to_string(&Entity {
            id,
            env_num: 1,
            entity_type_id: svc_type,
            name: format!("Service-{i:04}"),
            description: "service node".into(),
            data_level: DataLevel::default(),
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let id_s = id.to_string();
        conn.execute(
            "INSERT OR REPLACE INTO entities(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }

    for d in 1..DIRECTORIES {
        let rid = det_uuid(5, d);
        let body = serde_json::to_string(&Relationship {
            id: rid,
            env_num: 1,
            relationship_type_id: BELONGS_TO,
            source_entity_id: dir_ids[d],
            target_entity_id: dir_ids[d / 3],
            description: "目录归属".into(),
            is_pinned: false,
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let id_s = rid.to_string();
        conn.execute(
            "INSERT OR REPLACE INTO relationships(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }

    for r in 0..RELATIONSHIPS {
        let rid = det_uuid(6, r);
        let body = serde_json::to_string(&Relationship {
            id: rid,
            env_num: 1,
            relationship_type_id: calls_rt,
            source_entity_id: svc_ids[r % svc_ids.len()],
            target_entity_id: svc_ids[(r * 7 + 13) % svc_ids.len()],
            description: "calls".into(),
            is_pinned: false,
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let id_s = rid.to_string();
        conn.execute(
            "INSERT OR REPLACE INTO relationships(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }

    conn.execute("COMMIT", ()).await.unwrap();
    drop(conn);
    drop(db);
}

async fn send_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    if_none_match: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Vec<u8>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("x-actor-id", "tester")
        .header("x-actor-role", "admin");
    if let Some(inm) = if_none_match {
        b = b.header(header::IF_NONE_MATCH, inm);
    }
    let req = match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let etag = resp
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec();
    (status, etag, bytes)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn directories_cache_etag_invalidation_and_ab_benchmark() {
    let dir = tempfile::tempdir_in("/dev/shm").unwrap_or_else(|_| tempfile::tempdir().unwrap());
    let db_path = dir.path().join("ontology.db");
    let files_dir = dir.path().join("files");
    {
        let _init = AppState::open(&db_path, &files_dir).await.unwrap();
    }
    seed_env(&db_path).await;
    let state = AppState::open(&db_path, &files_dir).await.unwrap();
    let app = router(state.clone());

    // 1. Cold full scan (fresh cache miss)
    let t_cold = Instant::now();
    let (st_cold, etag_cold, bytes_cold) =
        send_req(&app, "GET", "/envs/debug/directories/tree", None, None).await;
    let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_cold, StatusCode::OK);
    let etag_cold = etag_cold.expect("ETag on 200 OK");
    let json_cold: Value = serde_json::from_slice(&bytes_cold).unwrap();
    assert_eq!(json_cold["root_id"], json!(ROOT_DIRECTORY));
    assert_eq!(json_cold["items"].as_array().unwrap().len(), DIRECTORIES);

    // 2. Warm 200 OK from CachedEnvGraph prebuilt Bytes
    let warm_iters: usize = if cfg!(debug_assertions) { 50 } else { 300 };
    let t_warm = Instant::now();
    for _ in 0..warm_iters {
        let (st, et, body) =
            send_req(&app, "GET", "/envs/debug/directories/tree", None, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(et.as_deref(), Some(etag_cold.as_str()));
        assert_eq!(body, bytes_cold);
    }
    let warm_200_ms = t_warm.elapsed().as_secs_f64() * 1000.0 / (warm_iters as f64);

    // 3. 304 Not Modified via If-None-Match
    let t_304 = Instant::now();
    for _ in 0..warm_iters {
        let (st, et, body) = send_req(
            &app,
            "GET",
            "/envs/debug/directories/tree",
            Some(&etag_cold),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_MODIFIED);
        assert_eq!(et.as_deref(), Some(etag_cold.as_str()));
        assert!(body.is_empty());
    }
    let warm_304_ms = t_304.elapsed().as_secs_f64() * 1000.0 / (warm_iters as f64);

    // 4. Write invalidation: create -> move -> delete must rotate ETag & stay linearizable
    let (st_c, _, c_bytes) = send_req(
        &app,
        "POST",
        "/envs/debug/directories/tree",
        None,
        Some(json!({"name": "NewDir", "description": "created", "parent_id": ROOT_DIRECTORY})),
    )
    .await;
    assert_eq!(st_c, StatusCode::OK);
    let new_id = serde_json::from_slice::<Value>(&c_bytes).unwrap()["item"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (st_ac, et_ac, b_ac) = send_req(
        &app,
        "GET",
        "/envs/debug/directories/tree",
        Some(&etag_cold),
        None,
    )
    .await;
    assert_eq!(st_ac, StatusCode::OK);
    let et_ac = et_ac.unwrap();
    assert_ne!(et_ac, etag_cold);
    assert_eq!(
        serde_json::from_slice::<Value>(&b_ac).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        DIRECTORIES + 1
    );

    let target_parent = det_uuid(3, 1);
    let (st_m, _, _) = send_req(
        &app,
        "PATCH",
        &format!("/envs/debug/directories/{new_id}/move"),
        None,
        Some(json!({"parent_id": target_parent})),
    )
    .await;
    assert_eq!(st_m, StatusCode::OK);
    let (st_am, et_am, b_am) = send_req(
        &app,
        "GET",
        "/envs/debug/directories/tree",
        Some(&et_ac),
        None,
    )
    .await;
    assert_eq!(st_am, StatusCode::OK);
    let et_am = et_am.unwrap();
    assert_ne!(et_am, et_ac);
    let moved_json: Value = serde_json::from_slice(&b_am).unwrap();
    let moved = moved_json["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"].as_str() == Some(new_id.as_str()))
        .unwrap();
    assert_eq!(moved["parent_id"], json!(target_parent));

    let (st_d, _, _) = send_req(
        &app, "PATCH", &format!("/envs/debug/directories/{new_id}"), None,
        Some(json!({"name": "NewDir", "description": "deleted", "is_deleted": true, "expected_revision": 1})),
    ).await;
    assert_eq!(st_d, StatusCode::OK);
    let (st_ad, et_ad, b_ad) = send_req(
        &app,
        "GET",
        "/envs/debug/directories/tree",
        Some(&et_am),
        None,
    )
    .await;
    assert_eq!(st_ad, StatusCode::OK);
    assert_ne!(et_ad.as_deref(), Some(et_am.as_str()));
    assert_eq!(
        serde_json::from_slice::<Value>(&b_ad).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        DIRECTORIES
    );

    // 5. include_deleted=true also supports ETag/304
    let (st_inc, et_inc, b_inc) = send_req(
        &app,
        "GET",
        "/envs/debug/directories/tree?include_deleted=true",
        None,
        None,
    )
    .await;
    assert_eq!(st_inc, StatusCode::OK);
    let et_inc = et_inc.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&b_inc).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        DIRECTORIES + 1
    );
    let (st_inc304, _, b_inc304) = send_req(
        &app,
        "GET",
        "/envs/debug/directories/tree?include_deleted=true",
        Some(&et_inc),
        None,
    )
    .await;
    assert_eq!(st_inc304, StatusCode::NOT_MODIFIED);
    assert!(b_inc304.is_empty());

    let warm_200_speedup = cold_ms / warm_200_ms.max(1e-9);
    let warm_304_speedup = cold_ms / warm_304_ms.max(1e-9);
    let bench = json!({
        "dataset": { "entities": ENTITIES, "directories": DIRECTORIES, "relationships": RELATIONSHIPS },
        "cold_full_scan_ms": (cold_ms * 1000.0).round() / 1000.0,
        "warm_200_ms": (warm_200_ms * 10000.0).round() / 10000.0,
        "warm_304_ms": (warm_304_ms * 10000.0).round() / 10000.0,
        "warm_200_speedup": (warm_200_speedup * 100.0).round() / 100.0,
        "warm_304_speedup": (warm_304_speedup * 100.0).round() / 100.0,
    });
    println!("BENCH_JSON:{bench}");

    if !cfg!(debug_assertions) {
        assert!(
            warm_200_ms < 0.5,
            "warm 200 OK must be < 0.5ms, got {warm_200_ms:.4}ms"
        );
        assert!(
            warm_304_ms < 0.5,
            "warm 304 must be < 0.5ms, got {warm_304_ms:.4}ms"
        );
        assert!(
            warm_200_speedup >= 50.0,
            "expected warm 200 speedup >= 50x, got {warm_200_speedup:.2}x"
        );
    }
}

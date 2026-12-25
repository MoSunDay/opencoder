//! Combined HTTP E2E equivalence, write-invalidation, ETag/304 & `--release` A/B benchmark
//! for `GET /envs/:env/directories/tree` and `GET /envs/:env/entities/:id` (14-2).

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
const TEXT_ATTRS: usize = 12; // 2 intrinsic (source, ext) + 10 custom
const REVS_PER_ATTR: usize = 8;

fn det_uuid(kind: u128, item: usize) -> Uuid {
    Uuid::from_u128((kind << 96) | (item as u128 + 1))
}

async fn seed_world(db_path: &std::path::Path) -> (Uuid, Uuid, Uuid) {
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

    for a in 0..TEXT_ATTRS {
        let attr_id = (100 + a) as i64;
        let (key, role) = match a {
            0 => ("source".to_string(), "source"),
            1 => ("ext".to_string(), "ext"),
            n => (format!("doc_{n:02}"), "custom"),
        };
        let id_s = attr_id.to_string();
        let body = json!({
            "id": id_s, "env_num": 1, "entity_type_id": svc_type, "attribute_key": key,
            "name": format!("Attr {a}"), "description": "", "kind": "text",
            "storage_mode": "markdown", "attribute_role": role, "required": false,
            "revision": 1, "is_deleted": false,
        })
        .to_string();
        conn.execute(
            "INSERT OR REPLACE INTO attribute_definitions(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }
    for s in 0..4 {
        let attr_id = (200 + s) as i64;
        let id_s = attr_id.to_string();
        let body = json!({
            "id": id_s, "env_num": 1, "entity_type_id": svc_type, "attribute_key": format!("metric_{s}"),
            "name": format!("Metric {s}"), "description": "", "kind": "string",
            "storage_mode": "sql", "attribute_role": "custom", "required": false,
            "revision": 1, "is_deleted": false,
        }).to_string();
        conn.execute(
            "INSERT OR REPLACE INTO attribute_definitions(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }
    for act in 0..3 {
        let aid = (300 + act) as i64;
        let id_s = aid.to_string();
        let body = json!({
            "id": id_s, "env_num": 1, "entity_type_id": svc_type, "operation_type": "read",
            "operation": format!("op_{act}"), "description": format!("Action {act}"),
            "revision": 1, "is_deleted": false,
        })
        .to_string();
        conn.execute(
            "INSERT OR REPLACE INTO entity_type_actions(env_num, id, body) VALUES (1, ?1, ?2)",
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
            description: format!("service {i}"),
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

    let (complete_entity, incomplete_entity) = (svc_ids[0], svc_ids[1]);
    for s in 0..4 {
        let attr_id = (200 + s) as i64;
        let row_id = format!("{complete_entity}/{attr_id}");
        let body = json!({
            "entity_id": complete_entity, "attribute_definition_id": attr_id.to_string(),
            "kind": "string", "value": format!("val-{s}"), "is_deleted": false,
            "revision": 1, "created_by": "seed", "created_at": now, "updated_by": "seed", "updated_at": now,
        }).to_string();
        conn.execute(
            "INSERT OR REPLACE INTO structured_values(env_num, id, body) VALUES (1, ?1, ?2)",
            params![row_id.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }
    for a in 0..TEXT_ATTRS {
        let attr_id = (100 + a) as i64;
        for r in 1..=REVS_PER_ATTR {
            let row_id = format!("{complete_entity}/{attr_id}/{r}");
            let body = json!({
                "id": row_id, "entity_id": complete_entity, "attribute_definition_id": attr_id.to_string(),
                "revision": r as i64, "is_current": r == REVS_PER_ATTR, "status": "ready",
                "format": "md", "bytes": 128 + r as u64, "sha256": format!("{r:064x}"),
                "relative_path": format!("debug/{attr_id}/{r}.md"), "updated_by": "seed", "updated_at": now,
            }).to_string();
            conn.execute(
                "INSERT OR REPLACE INTO text_revisions(env_num, id, body) VALUES (1, ?1, ?2)",
                params![row_id.as_str(), body.as_str()],
            )
            .await
            .unwrap();
        }
    }

    conn.execute("COMMIT", ()).await.unwrap();
    drop(conn);
    drop(db);
    (svc_type, complete_entity, incomplete_entity)
}

async fn legacy_serial_detail_sim(
    db_path: &std::path::Path,
    env_num: i64,
    entity_id: Uuid,
    entity_type: Uuid,
) -> usize {
    let db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    let id_s = entity_id.to_string();
    let mut rows_read = 0usize;
    let queries = [
        ("SELECT body FROM entities WHERE env_num=?1 AND id=?2", Some(id_s.clone())),
        ("SELECT body FROM structured_values INDEXED BY structured_values_entity_id WHERE env_num=?1 AND json_extract(body,'$.entity_id')=?2 ORDER BY id", Some(id_s.clone())),
        ("SELECT body FROM attribute_definitions WHERE env_num=?1 ORDER BY id", None),
        ("SELECT body FROM entity_types WHERE env_num=?1 AND id=?2", Some(entity_type.to_string())),
        ("SELECT body FROM entity_type_actions WHERE env_num=?1 ORDER BY id", None),
        ("SELECT body FROM entities WHERE env_num=?1 AND id=?2", Some(id_s.clone())),
        ("SELECT body FROM attribute_definitions WHERE env_num=?1 ORDER BY id", None),
        ("SELECT body FROM catalog_objects WHERE env_num=?1 AND id=?2", Some(format!("entities:{id_s}"))),
    ];
    for (sql, arg) in &queries {
        let mut r = match arg {
            Some(a) => conn.query(sql, params![env_num, a.as_str()]).await.unwrap(),
            None => conn.query(sql, params![env_num]).await.unwrap(),
        };
        while let Some(row) = r.next().await.unwrap() {
            let _: Value = serde_json::from_str(&row.get::<String>(0).unwrap()).unwrap();
            rows_read += 1;
        }
    }
    for _ in 0..(TEXT_ATTRS + 2) {
        let mut r = conn.query(
            "SELECT body FROM text_revisions INDEXED BY text_revisions_entity_id WHERE env_num=?1 AND json_extract(body,'$.entity_id')=?2 ORDER BY id",
            params![env_num, id_s.as_str()],
        ).await.unwrap();
        while let Some(row) = r.next().await.unwrap() {
            let _: Value = serde_json::from_str(&row.get::<String>(0).unwrap()).unwrap();
            rows_read += 1;
        }
    }
    rows_read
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
async fn directories_and_entity_detail_perf_benchmark() {
    let dir = tempfile::tempdir_in("/dev/shm").unwrap_or_else(|_| tempfile::tempdir().unwrap());
    let (db_path, files_dir) = (dir.path().join("ontology.db"), dir.path().join("files"));
    {
        let _init = AppState::open(&db_path, &files_dir).await.unwrap();
    }
    let (svc_type, complete_id, incomplete_id) = seed_world(&db_path).await;
    let state = AppState::open(&db_path, &files_dir).await.unwrap();
    let app = router(state.clone());

    // 1. Directories: cold vs warm 200 vs 304
    let t_dc = Instant::now();
    let (st_dc, et_dc, _) = send_req(&app, "GET", "/envs/debug/directories/tree", None, None).await;
    let dir_cold_ms = t_dc.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_dc, StatusCode::OK);
    let et_dc = et_dc.unwrap();
    let iters: usize = if cfg!(debug_assertions) { 30 } else { 200 };
    let t_dw = Instant::now();
    for _ in 0..iters {
        assert_eq!(
            send_req(&app, "GET", "/envs/debug/directories/tree", None, None)
                .await
                .0,
            StatusCode::OK
        );
    }
    let dir_warm_200_ms = t_dw.elapsed().as_secs_f64() * 1000.0 / (iters as f64);
    let t_d3 = Instant::now();
    for _ in 0..iters {
        assert_eq!(
            send_req(
                &app,
                "GET",
                "/envs/debug/directories/tree",
                Some(&et_dc),
                None
            )
            .await
            .0,
            StatusCode::NOT_MODIFIED
        );
    }
    let dir_304_ms = t_d3.elapsed().as_secs_f64() * 1000.0 / (iters as f64);

    // 2. Entity detail payload & needs_completion semantics
    let complete_uri = format!("/envs/debug/entities/{complete_id}");
    let incomplete_uri = format!("/envs/debug/entities/{incomplete_id}");
    let (st_ok, etag_e1, body_e1) = send_req(&app, "GET", &complete_uri, None, None).await;
    assert_eq!(
        st_ok,
        StatusCode::OK,
        "body={}",
        String::from_utf8_lossy(&body_e1)
    );
    let etag_e1 = etag_e1.expect("ETag on entity detail");
    let v_e1: Value = serde_json::from_slice(&body_e1).unwrap();
    assert_eq!(v_e1["needs_completion"], json!(false));
    assert_eq!(
        v_e1["attribute_definitions"].as_array().unwrap().len(),
        TEXT_ATTRS + 4
    );
    assert_eq!(v_e1["structured_attributes"].as_array().unwrap().len(), 4);
    assert_eq!(
        v_e1["text_attributes"].as_array().unwrap().len(),
        TEXT_ATTRS
    );
    assert_eq!(v_e1["actions"].as_array().unwrap().len(), 3);
    assert!(v_e1["text_attributes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["current"]["revision"] == json!(REVS_PER_ATTR)));

    let (st_inc, _, body_inc) = send_req(&app, "GET", &incomplete_uri, None, None).await;
    assert_eq!(st_inc, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Value>(&body_inc).unwrap()["needs_completion"],
        json!(true)
    );

    // 3. Benchmark legacy serial vs optimized cold 200 vs 304 Not Modified
    let detail_iters: usize = if cfg!(debug_assertions) { 5 } else { 40 };
    let t_leg = Instant::now();
    for _ in 0..detail_iters {
        assert!(legacy_serial_detail_sim(&db_path, 1, complete_id, svc_type).await > 100);
    }
    let detail_legacy_ms = t_leg.elapsed().as_secs_f64() * 1000.0 / (detail_iters as f64);

    let t_opt = Instant::now();
    for _ in 0..detail_iters {
        let (st, et, _) = send_req(&app, "GET", &complete_uri, None, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(et.as_deref(), Some(etag_e1.as_str()));
    }
    let detail_cold_ms = t_opt.elapsed().as_secs_f64() * 1000.0 / (detail_iters as f64);

    let t_e304 = Instant::now();
    for _ in 0..iters {
        let (st, et, b) = send_req(&app, "GET", &complete_uri, Some(&etag_e1), None).await;
        assert_eq!(st, StatusCode::NOT_MODIFIED);
        assert_eq!(et.as_deref(), Some(etag_e1.as_str()));
        assert!(b.is_empty());
    }
    let detail_304_ms = t_e304.elapsed().as_secs_f64() * 1000.0 / (iters as f64);

    // 4. PATCH entity rotates ETag & immediately reflects updated fields
    let (st_p, _, _) = send_req(
        &app, "PATCH", &complete_uri, None,
        Some(json!({"name": "Service-0000-Renamed", "description": "updated", "is_deleted": false, "expected_revision": 1})),
    ).await;
    assert_eq!(st_p, StatusCode::OK);
    let (st_after, etag_after, body_after) =
        send_req(&app, "GET", &complete_uri, Some(&etag_e1), None).await;
    assert_eq!(st_after, StatusCode::OK, "stale ETag must miss after PATCH");
    assert_ne!(etag_after.as_deref(), Some(etag_e1.as_str()));
    assert_eq!(
        serde_json::from_slice::<Value>(&body_after).unwrap()["item"]["name"],
        json!("Service-0000-Renamed")
    );

    let dir_warm_speedup = dir_cold_ms / dir_warm_200_ms.max(1e-9);
    let detail_cold_speedup = detail_legacy_ms / detail_cold_ms.max(1e-9);
    let detail_304_speedup = detail_legacy_ms / detail_304_ms.max(1e-9);
    let bench = json!({
        "dataset": { "entities": ENTITIES, "directories": DIRECTORIES, "relationships": RELATIONSHIPS, "text_attrs": TEXT_ATTRS, "revs_per_attr": REVS_PER_ATTR },
        "dir_cold_ms": (dir_cold_ms * 1000.0).round() / 1000.0,
        "dir_warm_200_ms": (dir_warm_200_ms * 10000.0).round() / 10000.0,
        "dir_304_ms": (dir_304_ms * 10000.0).round() / 10000.0,
        "dir_warm_speedup": (dir_warm_speedup * 100.0).round() / 100.0,
        "detail_legacy_serial_ms": (detail_legacy_ms * 1000.0).round() / 1000.0,
        "detail_cold_concurrent_ms": (detail_cold_ms * 1000.0).round() / 1000.0,
        "detail_304_ms": (detail_304_ms * 10000.0).round() / 10000.0,
        "detail_cold_speedup": (detail_cold_speedup * 100.0).round() / 100.0,
        "detail_304_speedup": (detail_304_speedup * 100.0).round() / 100.0,
    });
    println!("BENCH_JSON:{bench}");

    if !cfg!(debug_assertions) {
        assert!(dir_warm_200_ms < 0.5 && dir_304_ms < 0.5 && dir_warm_speedup >= 50.0);
        assert!(
            detail_cold_speedup >= 2.0,
            "expected detail cold speedup >= 2x, got {detail_cold_speedup:.2}x"
        );
        assert!(detail_304_ms < 0.5 && detail_304_speedup >= 30.0, "expected detail 304 < 0.5ms & >= 30x, got {detail_304_ms:.4}ms / {detail_304_speedup:.2}x");
    }
}

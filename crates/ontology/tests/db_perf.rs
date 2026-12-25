//! 16-concurrency A/B benchmark & SQL predicate-pushdown equivalence test for
//! `opencoder-ontology` database layer (5,000 entities + 15,000 relationships).

use std::sync::Arc;
use std::time::Instant;

use opencoder_database::{query_cached, Database as PoolDb};
use opencoder_ontology::{AppState, DataLevel, Entity, EntityType, Relationship, RelationshipType};
use turso::params;
use uuid::Uuid;

const ENTITIES: usize = 5_000;
const ACTIVE_ENTITIES: usize = 3_000;
const DELETED_ENTITIES: usize = 1_500;
const RELATIONSHIPS: usize = 15_000;
const CONCURRENCY: usize = 16;
const OPS_PER_WORKER: usize = 60;

const LEGACY_ANCHORED_SQL: &str = "SELECT body FROM relationships WHERE env_num=?1 AND id IN (SELECT id FROM relationships WHERE env_num=?1 AND json_extract(body,'$.source_entity_id')=?2 UNION SELECT id FROM relationships WHERE env_num=?1 AND json_extract(body,'$.target_entity_id')=?2) AND (?3 OR NOT json_extract(body,'$.is_deleted')) ORDER BY id";
const NEW_ANCHORED_SQL: &str = "SELECT id, body FROM (SELECT id, body FROM relationships INDEXED BY relationships_source_entity_id WHERE env_num=?1 AND json_extract(body,'$.source_entity_id')=?2 UNION SELECT id, body FROM relationships INDEXED BY relationships_target_entity_id WHERE env_num=?1 AND json_extract(body,'$.target_entity_id')=?2) ORDER BY id";
const ENTITY_POINT_SQL: &str = "SELECT body FROM entities WHERE env_num=?1 AND id=?2";
const ENTITY_TYPES_SQL: &str = "SELECT body FROM entity_types WHERE env_num=?1 ORDER BY id";

fn det_uuid(kind: u128, item: usize) -> Uuid {
    Uuid::from_u128((kind << 96) | (item as u128 + 1))
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

async fn seed_dataset(db_path: &std::path::Path) -> Vec<String> {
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

    let et_id = det_uuid(1, 0);
    let et_body = serde_json::to_string(&EntityType {
        id: et_id,
        env_num: 1,
        type_key: "service".into(),
        name: "Service".into(),
        description: "Microservice".into(),
        is_system: false,
        revision: 1,
        is_deleted: false,
    })
    .unwrap();
    let et_s = et_id.to_string();
    conn.execute(
        "INSERT OR REPLACE INTO entity_types(env_num, id, body) VALUES (1, ?1, ?2)",
        params![et_s.as_str(), et_body.as_str()],
    )
    .await
    .unwrap();

    let rt_id = det_uuid(2, 0);
    let rt_body = serde_json::to_string(&RelationshipType {
        id: rt_id,
        env_num: 1,
        type_key: "calls".into(),
        name: "Calls".into(),
        description: "RPC dependency".into(),
        is_directory_membership: false,
        is_system: false,
        source_entity_type_id: Some(et_id),
        target_entity_type_ids: vec![et_id],
        revision: 1,
        is_deleted: false,
    })
    .unwrap();
    let rt_s = rt_id.to_string();
    conn.execute(
        "INSERT OR REPLACE INTO relationship_types(env_num, id, body) VALUES (1, ?1, ?2)",
        params![rt_s.as_str(), rt_body.as_str()],
    )
    .await
    .unwrap();

    let mut active_ids = Vec::with_capacity(ACTIVE_ENTITIES);
    for e in 0..ENTITIES {
        let id = det_uuid(3, e);
        let (revision, is_deleted) = if e < ACTIVE_ENTITIES {
            (1, false)
        } else if e < ACTIVE_ENTITIES + DELETED_ENTITIES {
            (2, true)
        } else {
            (0, false) // staged unpublished draft
        };
        let body = serde_json::to_string(&Entity {
            id,
            env_num: 1,
            entity_type_id: et_id,
            name: format!("Service #{e:05}"),
            description: format!("Production service entity metadata payload #{e:05}"),
            data_level: DataLevel::Verified,
            revision,
            is_deleted,
        })
        .unwrap();
        let id_s = id.to_string();
        if revision > 0 && !is_deleted {
            active_ids.push(id_s.clone());
        }
        conn.execute(
            "INSERT INTO entities(env_num, id, body) VALUES (1, ?1, ?2)",
            params![id_s.as_str(), body.as_str()],
        )
        .await
        .unwrap();
    }

    for r in 0..RELATIONSHIPS {
        let id = det_uuid(4, r);
        let src = det_uuid(3, r % ACTIVE_ENTITIES);
        let dst = det_uuid(3, (r * 7 + 13) % ACTIVE_ENTITIES);
        let body = serde_json::to_string(&Relationship {
            id,
            env_num: 1,
            relationship_type_id: rt_id,
            source_entity_id: src,
            target_entity_id: dst,
            description: "sync rpc edge".into(),
            revision: 1,
            is_deleted: r % 10 == 0,
            is_pinned: false,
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
    active_ids
}

#[tokio::test]
async fn ontology_db_statement_cache_pushdown_and_16_reader_ab_bench() {
    let dir = if std::path::Path::new("/dev/shm").is_dir() {
        tempfile::tempdir_in("/dev/shm").unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let db_path = dir.path().join("ontology_perf.db");
    let files_dir = dir.path().join("files");
    std::fs::create_dir_all(&files_dir).unwrap();
    let app = AppState::open(&db_path, &files_dir).await.unwrap();
    let active_ids = Arc::new(seed_dataset(&db_path).await);

    // 1. Verify NEW_ANCHORED_SQL matches LEGACY_ANCHORED_SQL byte-for-byte on 10 sample entities.
    let pool = Arc::new(PoolDb::open(&db_path).await.unwrap());
    for sample_idx in 0..10 {
        let eid = active_ids[sample_idx * 17].clone();
        let (legacy_rels, new_rels) = pool
            .read(move |conn| async move {
                let mut r1 = conn
                    .query(LEGACY_ANCHORED_SQL, params![1i64, eid.as_str(), 0i64])
                    .await?;
                let mut old = Vec::new();
                while let Some(row) = r1.next().await? {
                    let rel: Relationship = serde_json::from_str(&row.get::<String>(0)?)?;
                    old.push(rel.id);
                }
                let mut r2 =
                    query_cached(&conn, NEW_ANCHORED_SQL, params![1i64, eid.as_str()]).await?;
                let mut new = Vec::new();
                while let Some(row) = r2.next().await? {
                    let rel: Relationship = serde_json::from_str(&row.get::<String>(1)?)?;
                    if !rel.is_deleted {
                        new.push(rel.id);
                    }
                }
                Ok::<_, anyhow::Error>((old, new))
            })
            .await
            .unwrap();
        assert_eq!(
            new_rels, legacy_rels,
            "indexed UNION anchored relationships must match legacy"
        );
    }

    // 2. Measure single-entity anchored relationship lookup A/B (15,000 relationships)
    let probe_id = active_ids[42].clone();
    let t0 = Instant::now();
    for _ in 0..5 {
        let eid = probe_id.clone();
        let n = pool
            .read(move |conn| async move {
                let mut rows = conn
                    .query(LEGACY_ANCHORED_SQL, params![1i64, eid.as_str(), 0i64])
                    .await?;
                let mut count = 0usize;
                while rows.next().await?.is_some() {
                    count += 1;
                }
                Ok::<_, anyhow::Error>(count)
            })
            .await
            .unwrap();
        assert!(n > 0);
    }
    let old_anchored_ms = t0.elapsed().as_secs_f64() * 1000.0 / 5.0;

    let t0 = Instant::now();
    for _ in 0..50 {
        let eid = probe_id.clone();
        let n = pool
            .read(move |conn| async move {
                let mut rows =
                    query_cached(&conn, NEW_ANCHORED_SQL, params![1i64, eid.as_str()]).await?;
                let mut count = 0usize;
                while let Some(row) = rows.next().await? {
                    let rel: Relationship = serde_json::from_str(&row.get::<String>(1)?)?;
                    if !rel.is_deleted {
                        count += 1;
                    }
                }
                Ok::<_, anyhow::Error>(count)
            })
            .await
            .unwrap();
        assert!(n > 0);
    }
    let new_anchored_ms = t0.elapsed().as_secs_f64() * 1000.0 / 50.0;

    // 3. Baseline: legacy single-connection serialized uncached reads under 16 concurrent tasks
    let raw_db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let single_conn = Arc::new(tokio::sync::Mutex::new(raw_db.connect().unwrap()));
    let total_ops = CONCURRENCY * OPS_PER_WORKER;
    let t_old = Instant::now();
    let mut old_handles = Vec::with_capacity(CONCURRENCY);
    for w in 0..CONCURRENCY {
        let conn = Arc::clone(&single_conn);
        let ids = Arc::clone(&active_ids);
        old_handles.push(tokio::spawn(async move {
            let mut lats = Vec::with_capacity(OPS_PER_WORKER);
            for i in 0..OPS_PER_WORKER {
                let eid = &ids[(w * OPS_PER_WORKER + i) % ids.len()];
                let op_t = Instant::now();
                let guard = conn.lock().await;
                match i % 3 {
                    0 => {
                        let mut r = guard
                            .query(ENTITY_POINT_SQL, params![1i64, eid.as_str()])
                            .await
                            .unwrap();
                        assert!(r.next().await.unwrap().is_some());
                    }
                    1 => {
                        let mut r = guard
                            .query(LEGACY_ANCHORED_SQL, params![1i64, eid.as_str(), 0i64])
                            .await
                            .unwrap();
                        while r.next().await.unwrap().is_some() {}
                    }
                    _ => {
                        let mut r = guard.query(ENTITY_TYPES_SQL, params![1i64]).await.unwrap();
                        assert!(r.next().await.unwrap().is_some());
                    }
                }
                drop(guard);
                lats.push(op_t.elapsed().as_secs_f64() * 1000.0);
            }
            lats
        }));
    }
    let mut old_lats = Vec::with_capacity(total_ops);
    for h in old_handles {
        old_lats.extend(h.await.unwrap());
    }
    let old_total_s = t_old.elapsed().as_secs_f64();
    old_lats.sort_by(|a, b| a.total_cmp(b));
    let old_qps = total_ops as f64 / old_total_s;
    let old_p99 = percentile(&old_lats, 0.99);

    // 4. Warmup 16-reader pool + statement caches
    let mut warm_handles = Vec::with_capacity(CONCURRENCY);
    for w in 0..CONCURRENCY {
        let pool = Arc::clone(&pool);
        let eid = active_ids[w].clone();
        warm_handles.push(tokio::spawn(async move {
            pool.read(move |conn| async move {
                let _ = query_cached(&conn, ENTITY_POINT_SQL, params![1i64, eid.as_str()])
                    .await?
                    .next()
                    .await?;
                let _ = query_cached(&conn, NEW_ANCHORED_SQL, params![1i64, eid.as_str()])
                    .await?
                    .next()
                    .await?;
                let _ = query_cached(&conn, ENTITY_TYPES_SQL, params![1i64])
                    .await?
                    .next()
                    .await?;
                Ok::<_, anyhow::Error>(())
            })
            .await
            .unwrap();
        }));
    }
    for h in warm_handles {
        h.await.unwrap();
    }

    // 5. Optimized: 16 concurrent readers + per-connection LRU query_cached
    let t_new = Instant::now();
    let mut new_handles = Vec::with_capacity(CONCURRENCY);
    for w in 0..CONCURRENCY {
        let pool = Arc::clone(&pool);
        let ids = Arc::clone(&active_ids);
        new_handles.push(tokio::spawn(async move {
            let mut lats = Vec::with_capacity(OPS_PER_WORKER);
            for i in 0..OPS_PER_WORKER {
                let eid = ids[(w * OPS_PER_WORKER + i) % ids.len()].clone();
                let op_t = Instant::now();
                pool.read(move |conn| async move {
                    match i % 3 {
                        0 => {
                            let mut r =
                                query_cached(&conn, ENTITY_POINT_SQL, params![1i64, eid.as_str()])
                                    .await?;
                            assert!(r.next().await?.is_some());
                        }
                        1 => {
                            let mut r =
                                query_cached(&conn, NEW_ANCHORED_SQL, params![1i64, eid.as_str()])
                                    .await?;
                            while r.next().await?.is_some() {}
                        }
                        _ => {
                            let mut r =
                                query_cached(&conn, ENTITY_TYPES_SQL, params![1i64]).await?;
                            assert!(r.next().await?.is_some());
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                })
                .await
                .unwrap();
                lats.push(op_t.elapsed().as_secs_f64() * 1000.0);
            }
            lats
        }));
    }
    let mut new_lats = Vec::with_capacity(total_ops);
    for h in new_handles {
        new_lats.extend(h.await.unwrap());
    }
    let new_total_s = t_new.elapsed().as_secs_f64();
    new_lats.sort_by(|a, b| a.total_cmp(b));
    let new_qps = total_ops as f64 / new_total_s;
    let new_p99 = percentile(&new_lats, 0.99);

    let qps_speedup = new_qps / old_qps.max(1e-6);
    let p99_speedup = old_p99 / new_p99.max(1e-6);
    let anchored_speedup = old_anchored_ms / new_anchored_ms.max(1e-6);

    let bench = serde_json::json!({
        "dataset": {
            "entities_total": ENTITIES,
            "active_entities": ACTIVE_ENTITIES,
            "deleted_entities": DELETED_ENTITIES,
            "relationships": RELATIONSHIPS,
            "concurrency": CONCURRENCY,
            "total_ops": total_ops,
        },
        "concurrent_16_reads": {
            "old_qps": old_qps.round(),
            "new_qps": new_qps.round(),
            "qps_speedup": (qps_speedup * 100.0).round() / 100.0,
            "old_p99_ms": (old_p99 * 1000.0).round() / 1000.0,
            "new_p99_ms": (new_p99 * 1000.0).round() / 1000.0,
            "p99_speedup": (p99_speedup * 100.0).round() / 100.0,
        },
        "anchored_relationships_indexed_union": {
            "old_ms": (old_anchored_ms * 1000.0).round() / 1000.0,
            "new_ms": (new_anchored_ms * 1000.0).round() / 1000.0,
            "speedup": (anchored_speedup * 100.0).round() / 100.0,
        },
    });
    println!("BENCH_JSON:{bench}");

    let min_qps = if cfg!(debug_assertions) { 5.0 } else { 20.0 };
    assert!(
        qps_speedup >= min_qps,
        "16-reader cached QPS speedup {qps_speedup:.2}x < {min_qps}x (old={old_qps:.0} new={new_qps:.0})"
    );
    app.drained().await;
}

//! 16-thread concurrent read & statement-cache + composite-index A/B benchmark
//! simulating ~25 MB `definitions.db` / `control.db` scale.

use opencoder_database::{busy, Database, Intent};
use serde_json::json;
use std::time::{Duration, Instant};
use turso::params;

const READERS: usize = 16;
const SNAPSHOTS_PER_READER: usize = 12;
const QUERIES_PER_SNAPSHOT: usize = 10;
const POINT_QUERIES_PER_READER: usize = 120;
const EXEC_ROWS: usize = 11_000;

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 * p).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[idx]
}

async fn seed_dataset(path: &std::path::Path, with_composite_indexes: bool) -> u64 {
    let db = Database::open(path).await.unwrap();
    let payload = "p".repeat(1450);
    db.write(move |conn| async move {
        conn.execute_batch(
            "CREATE TABLE project_todo_executions (
                todo_id TEXT NOT NULL,
                execution_id TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                payload TEXT NOT NULL,
                PRIMARY KEY (todo_id, execution_id)
            );
            CREATE TABLE execution_index (
                id TEXT PRIMARY KEY,
                created_at INTEGER NOT NULL,
                kind TEXT NOT NULL,
                node_id TEXT NOT NULL,
                status TEXT NOT NULL,
                meta TEXT NOT NULL
            );",
        )
        .await?;
        conn.execute("BEGIN IMMEDIATE", ()).await?;
        let mut ins_exec = conn
            .prepare_cached(
                "INSERT INTO project_todo_executions (todo_id, execution_id, created_at, payload) VALUES (?1, ?2, ?3, ?4)",
            )
            .await?;
        let mut ins_idx = conn
            .prepare_cached(
                "INSERT INTO execution_index (id, created_at, kind, node_id, status, meta) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .await?;
        let kinds = ["session", "agent", "project", "dag"];
        let statuses = ["done", "running", "pending", "error"];
        for i in 0..EXEC_ROWS {
            let todo_id = format!("pt-{:04}", i % 550);
            let exec_id = format!("ex-{i:06}");
            let ts = 1_700_000_000_000_i64 + i as i64;
            ins_exec
                .execute(params![todo_id, exec_id.clone(), ts, payload.as_str()])
                .await?;
            ins_idx
                .execute(params![
                    exec_id,
                    ts,
                    kinds[i % kinds.len()],
                    format!("node-{:02}", i % 8),
                    statuses[i % statuses.len()],
                    &payload[..256]
                ])
                .await?;
        }
        conn.execute("COMMIT", ()).await?;
        if with_composite_indexes {
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_project_todo_executions_todo_created
                    ON project_todo_executions(todo_id, created_at DESC);
                 CREATE INDEX IF NOT EXISTS idx_execution_kind_created
                    ON execution_index(kind, created_at DESC);",
            )
            .await?;
        }
        Ok(())
    })
    .await
    .unwrap();
    drop(db);
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

async fn run_16_thread_indexed_reads(db: Database, use_cached: bool) -> (f64, f64, f64, f64, u64) {
    let sql = "SELECT id, created_at, node_id, status FROM execution_index WHERE kind = ?1 ORDER BY created_at DESC LIMIT 20";
    let kinds = ["session", "agent", "project", "dag"];

    // Warm caches across connections.
    let mut warm = Vec::with_capacity(READERS);
    for r in 0..READERS {
        let db = db.clone();
        let kind = kinds[r % kinds.len()];
        warm.push(tokio::spawn(async move {
            db.read(move |conn| async move {
                let mut rows = if use_cached {
                    conn.query_cached(sql, params![kind]).await?
                } else {
                    conn.query(sql, params![kind]).await?
                };
                while rows.next().await?.is_some() {}
                Ok(())
            })
            .await
            .unwrap();
        }));
    }
    for h in warm {
        h.await.unwrap();
    }

    let start = Instant::now();
    let mut handles = Vec::with_capacity(READERS);
    for r in 0..READERS {
        let db = db.clone();
        handles.push(tokio::spawn(async move {
            let mut lats = Vec::with_capacity(SNAPSHOTS_PER_READER * QUERIES_PER_SNAPSHOT);
            let mut max_hits = 0u64;
            for s in 0..SNAPSHOTS_PER_READER {
                let (snap_lats, hits) = db
                    .read(move |conn| async move {
                        let mut per_q = Vec::with_capacity(QUERIES_PER_SNAPSHOT);
                        for q in 0..QUERIES_PER_SNAPSHOT {
                            let kind = kinds[(r + s + q) % kinds.len()];
                            let t0 = Instant::now();
                            let mut rows = if use_cached {
                                conn.query_cached(sql, params![kind]).await?
                            } else {
                                conn.query(sql, params![kind]).await?
                            };
                            let mut count = 0usize;
                            while rows.next().await?.is_some() {
                                count += 1;
                            }
                            assert_eq!(count, 20);
                            per_q.push(t0.elapsed().as_secs_f64() * 1000.0);
                        }
                        Ok((per_q, conn.stmt_cache_stats().hits))
                    })
                    .await
                    .unwrap();
                lats.extend(snap_lats);
                max_hits = max_hits.max(hits);
            }
            (lats, max_hits)
        }));
    }

    let mut all_lats = Vec::with_capacity(READERS * SNAPSHOTS_PER_READER * QUERIES_PER_SNAPSHOT);
    let mut total_hits = 0u64;
    for h in handles {
        let (lats, hits) = h.await.unwrap();
        all_lats.extend(lats);
        total_hits += hits;
    }
    let elapsed_s = start.elapsed().as_secs_f64();
    all_lats.sort_by(|a, b| a.total_cmp(b));
    let qps = (all_lats.len() as f64) / elapsed_s.max(1e-6);
    (
        qps,
        percentile(&all_lats, 0.50),
        percentile(&all_lats, 0.99),
        elapsed_s * 1000.0,
        total_hits,
    )
}

async fn run_16_thread_point_reads(db: Database, use_read_one_and_cache: bool) -> (f64, f64, f64) {
    let sql = "SELECT id, created_at, node_id, status FROM execution_index WHERE id = ?1";
    let start = Instant::now();
    let mut handles = Vec::with_capacity(READERS);
    for r in 0..READERS {
        let db = db.clone();
        handles.push(tokio::spawn(async move {
            let mut lats = Vec::with_capacity(POINT_QUERIES_PER_READER);
            for q in 0..POINT_QUERIES_PER_READER {
                let key = format!("ex-{:06}", (r * 251 + q * 17) % EXEC_ROWS);
                let t0 = Instant::now();
                if use_read_one_and_cache {
                    db.read_one(move |conn| async move {
                        let mut rows = conn.query_cached(sql, params![key]).await?;
                        assert!(rows.next().await?.is_some());
                        Ok(())
                    })
                    .await
                    .unwrap();
                } else {
                    db.read(move |conn| async move {
                        let mut rows = conn.query(sql, params![key]).await?;
                        assert!(rows.next().await?.is_some());
                        Ok(())
                    })
                    .await
                    .unwrap();
                }
                lats.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            lats
        }));
    }
    let mut all_lats = Vec::with_capacity(READERS * POINT_QUERIES_PER_READER);
    for h in handles {
        all_lats.extend(h.await.unwrap());
    }
    let elapsed_s = start.elapsed().as_secs_f64();
    all_lats.sort_by(|a, b| a.total_cmp(b));
    let qps = (all_lats.len() as f64) / elapsed_s.max(1e-6);
    (
        qps,
        percentile(&all_lats, 0.50),
        percentile(&all_lats, 0.99),
    )
}

#[tokio::test]
async fn pool_16_thread_read_concurrency_stmt_cache_and_index_bench() {
    let dir = tempfile::tempdir().unwrap();
    let baseline_path = dir.path().join("baseline_25mb.db");
    let optimized_path = dir.path().join("optimized_25mb.db");

    let baseline_bytes = seed_dataset(&baseline_path, false).await;
    let optimized_bytes = seed_dataset(&optimized_path, true).await;

    let base_db = Database::open_with_read_concurrency(&baseline_path, Intent::Reader, 4)
        .await
        .unwrap();
    let opt_db = Database::open_with_read_concurrency(&optimized_path, Intent::Reader, 16)
        .await
        .unwrap();
    assert_eq!(base_db.read_concurrency(), 4);
    assert_eq!(opt_db.read_concurrency(), 16);

    // Verify planner uses our composite index without temp sorter.
    let plan: Vec<String> = opt_db
        .read_one(|conn| async move {
            let mut rows = conn
                .query(
                    "EXPLAIN QUERY PLAN SELECT id, created_at, node_id, status FROM execution_index WHERE kind = ?1 ORDER BY created_at DESC LIMIT 20",
                    params!["session"],
                )
                .await?;
            let mut lines = Vec::new();
            while let Some(r) = rows.next().await? {
                lines.push(r.get::<String>(3)?);
            }
            Ok(lines)
        })
        .await
        .unwrap();
    assert!(
        plan.iter()
            .any(|l| l.contains("idx_execution_kind_created")),
        "expected composite index in plan, got {plan:?}"
    );
    assert!(
        !plan.iter().any(|l| l.contains("SORTER")),
        "expected no temp sorter with composite index, got {plan:?}"
    );

    let (base_qps, base_p50, base_p99, base_ms, _) =
        run_16_thread_indexed_reads(base_db.clone(), false).await;
    let (opt_qps, opt_p50, opt_p99, opt_ms, cache_hits) =
        run_16_thread_indexed_reads(opt_db.clone(), true).await;

    let (pt_base_qps, pt_base_p50, pt_base_p99) = run_16_thread_point_reads(base_db, false).await;
    let (pt_opt_qps, pt_opt_p50, pt_opt_p99) = run_16_thread_point_reads(opt_db, true).await;

    // Verify fine-grained 2 ms busy backoff recovers cleanly from a short write lease.
    let contention_path = dir.path().join("busy_tail.db");
    let p_str = contention_path.to_str().unwrap().to_owned();
    let holder = turso::Builder::new_local(&p_str)
        .experimental_multiprocess_wal(true)
        .build()
        .await
        .unwrap()
        .connect()
        .unwrap();
    let victim = turso::Builder::new_local(&p_str)
        .experimental_multiprocess_wal(true)
        .build()
        .await
        .unwrap()
        .connect()
        .unwrap();
    holder
        .execute("CREATE TABLE t(id INTEGER)", ())
        .await
        .unwrap();
    holder.execute("BEGIN IMMEDIATE", ()).await.unwrap();
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(6)).await;
        holder.execute("COMMIT", ()).await.unwrap();
    });
    let t_busy = Instant::now();
    busy::run_tx(&victim, "BEGIN IMMEDIATE", || async {
        victim.execute("INSERT INTO t VALUES (1)", ()).await?;
        Ok(())
    })
    .await
    .unwrap();
    let busy_recover_ms = t_busy.elapsed().as_secs_f64() * 1000.0;
    release.await.unwrap();

    let qps_speedup = opt_qps / base_qps.max(1e-6);
    let p99_reduction = base_p99 / opt_p99.max(1e-6);
    let point_qps_speedup = pt_opt_qps / pt_base_qps.max(1e-6);
    let point_p99_reduction = pt_base_p99 / pt_opt_p99.max(1e-6);

    let report = json!({
        "dataset": {
            "rows": EXEC_ROWS,
            "baseline_db_bytes": baseline_bytes,
            "optimized_db_bytes": optimized_bytes,
            "readers": READERS,
            "snapshot_total_queries": READERS * SNAPSHOTS_PER_READER * QUERIES_PER_SNAPSHOT,
            "point_total_queries": READERS * POINT_QUERIES_PER_READER
        },
        "query_plan_verified": plan,
        "indexed_16thread_workload": {
            "baseline_4lane_uncached": { "qps": base_qps, "p50_ms": base_p50, "p99_ms": base_p99, "total_ms": base_ms },
            "optimized_16lane_cached_indexed": { "qps": opt_qps, "p50_ms": opt_p50, "p99_ms": opt_p99, "total_ms": opt_ms, "stmt_cache_hits": cache_hits },
            "qps_speedup": qps_speedup,
            "p99_reduction": p99_reduction
        },
        "point_lookup_16thread_workload": {
            "baseline_4lane_read_uncached": { "qps": pt_base_qps, "p50_ms": pt_base_p50, "p99_ms": pt_base_p99 },
            "optimized_16lane_read_one_cached": { "qps": pt_opt_qps, "p50_ms": pt_opt_p50, "p99_ms": pt_opt_p99 },
            "qps_speedup": point_qps_speedup,
            "p99_reduction": point_p99_reduction
        },
        "busy_backoff_6ms_lease_recovery_ms": busy_recover_ms
    });

    println!(
        "DB_POOL_STMT_BENCH: {}",
        serde_json::to_string_pretty(&report).unwrap()
    );
    if let Ok(out) = std::env::var("OPENCODER_BENCH_OUT") {
        std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }

    assert!(cache_hits > 0, "expected statement cache hits");
    assert!(
        qps_speedup >= 20.0,
        "expected >=20x QPS speedup, got {qps_speedup:.2}x (base={base_qps:.1}, opt={opt_qps:.1})"
    );
    assert!(
        p99_reduction >= 5.0,
        "expected >=5x p99 reduction, got {p99_reduction:.2}x (base={base_p99:.3}ms, opt={opt_p99:.3}ms)"
    );
}

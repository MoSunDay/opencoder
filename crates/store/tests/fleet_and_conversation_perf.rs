//! Equivalence & 16-reader concurrent A/B benchmark for FleetStore (control.db)
//! and TursoStore conversation/project hot paths with LRU statement caching (13-1).

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use opencoder_store::fleet::FleetStore;
use opencoder_store::project::comments::CommentQuery;
use opencoder_store::{ProjectStore, Store, TursoStore};
use tokio::sync::Mutex;
use turso::params;

const EXECUTIONS: usize = 3_000;
const OPERATORS: usize = 100;
const CAP_DEFS: usize = 50;
const SESSIONS: usize = 200;
const MSGS_PER_SESSION: usize = 10;
const EVENTS_PER_SESSION: usize = 10;
const TODOS: usize = 200;
const COMMENTS_PER_TODO: usize = 8;
const CONCURRENCY: usize = 16;

fn fast_tempdir() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm").unwrap_or_else(|_| tempfile::tempdir().expect("tempdir"))
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

async fn seed_fleet_db(path: &Path) -> FleetStore {
    drop(FleetStore::open(path).await.expect("init FleetStore"));
    let db = turso::Builder::new_local(path.to_str().unwrap())
        .build()
        .await
        .expect("raw fleet db");
    let conn = db.connect().expect("raw fleet conn");
    conn.execute("BEGIN IMMEDIATE", ()).await.unwrap();
    for i in 0..EXECUTIONS {
        let status = match i % 20 {
            0 => "running",
            1 => "pending",
            _ => "done",
        };
        let kind = if i % 3 == 0 { "agent" } else { "dag" };
        conn.execute(
            "INSERT INTO execution_index(id,created_at,kind,node_id,status) VALUES (?1,?2,?3,?4,?5)",
            params![format!("exec-{i:05}"), 1_700_000_000_i64 + i as i64, kind, "node-01", status],
        )
        .await
        .unwrap();
    }
    for i in 0..OPERATORS {
        let id = format!("op-{i:03}");
        let body = serde_json::json!({
            "id": id,
            "node_id": "node-01",
            "name": format!("Operator {i}"),
            "role": if i == 0 { "root" } else { "isolated" },
            "linux_username": format!("op_{i:03}"),
            "home_dir": format!("/home/op_{i:03}"),
            "enabled": true,
            "created_at": 1_700_000_000_i64,
            "updated_at": 1_700_000_000_i64
        })
        .to_string();
        conn.execute(
            "INSERT INTO fleet_definitions(kind,id,body) VALUES ('node_operator',?1,?2)",
            params![id, body],
        )
        .await
        .unwrap();
    }
    for i in 0..CAP_DEFS {
        let id = format!("cap-{i:03}");
        let body = serde_json::json!({
            "target": format!("agent/worker-{i}"),
            "required_inputs": ["task"],
            "required_outputs": ["summary"]
        })
        .to_string();
        conn.execute(
            "INSERT INTO fleet_definitions(kind,id,body) VALUES ('capability_target',?1,?2)",
            params![id, body],
        )
        .await
        .unwrap();
    }
    conn.execute("COMMIT", ()).await.unwrap();
    drop(conn);
    drop(db);
    FleetStore::open(path).await.expect("reopen FleetStore")
}

async fn seed_definitions_db(path: &Path) -> TursoStore {
    drop(TursoStore::open(path).await.expect("init TursoStore"));
    let db = turso::Builder::new_local(path.to_str().unwrap())
        .build()
        .await
        .expect("raw def db");
    let conn = db.connect().expect("raw def conn");
    conn.execute("BEGIN IMMEDIATE", ()).await.unwrap();
    let blocks_json = r#"[{"type":"text","text":"Bench message payload with realistic content."}]"#;
    let usage_json = r#"{"input_tokens":120,"output_tokens":45}"#;
    let ev_payload = r#"{"delta":"chunk"}"#;
    for s in 0..SESSIONS {
        let sid = format!("sess-{s:04}");
        let ts = 1_700_000_000_i64 + s as i64;
        conn.execute(
            "INSERT INTO sessions(id,title,agent,model,workdir_hash,created_at,updated_at) VALUES (?1,?2,'act','m','h1',?3,?3)",
            params![sid.clone(), format!("Session {s}"), ts],
        )
        .await
        .unwrap();
        for m in 0..MSGS_PER_SESSION {
            conn.execute(
                "INSERT INTO messages(id,session_id,role,agent,model,blocks_json,usage_json,created_at,synthetic) VALUES (?1,?2,'assistant','act','m',?3,?4,?5,0)",
                params![format!("m-{s:04}-{m:02}"), sid.clone(), blocks_json, usage_json, ts + m as i64],
            )
            .await
            .unwrap();
        }
        for e in 0..EVENTS_PER_SESSION {
            conn.execute(
                "INSERT INTO session_events(session_id,type,payload_json,sse_kind,ts) VALUES (?1,'text_delta',?2,'delta',?3)",
                params![sid.clone(), ev_payload, ts + e as i64],
            )
            .await
            .unwrap();
        }
        conn.execute(
            "INSERT INTO bg_shells(bg_id,session_id,command,workdir,pid,status,output_path,started_at) VALUES (?1,?2,'echo ok','/repo',1234,'running','/tmp/bg.log',?3)",
            params![format!("bg-{s:04}"), sid, ts],
        )
        .await
        .unwrap();
    }
    conn.execute(
        "INSERT INTO project_goals(id,title,detail_md,status,sort_key,created_at,updated_at,current_summary,summary_updated_at) VALUES ('g-01','G','','active',10,1,1,'',NULL)",
        (),
    )
    .await
    .unwrap();
    conn.execute(
        "INSERT INTO project_initiatives(id,goal_id,title,detail_md,sort_key,created_at,updated_at,current_summary,summary_updated_at) VALUES ('i-01','g-01','I','',10,1,1,'',NULL)",
        (),
    )
    .await
    .unwrap();
    for t in 0..TODOS {
        let tid = format!("pt-{t:04}");
        let ts = 1_700_000_000_i64 + t as i64;
        conn.execute(
            "INSERT INTO project_todos(id,initiative_id,title,draft,plan_md,status,board_status,position,capability_id,agent,executor_kind,executor_ref,executor_spec,active_session_id,created_at,updated_at) VALUES (?1,'i-01',?2,'draft body',NULL,'draft','todo',?3,NULL,'act','agent',NULL,NULL,NULL,?4,?4)",
            params![tid.clone(), format!("Todo {t}"), t as i64, ts],
        )
        .await
        .unwrap();
        for c in 0..COMMENTS_PER_TODO {
            conn.execute(
                "INSERT INTO project_todo_comments(todo_id,request_id,body_md,author_kind,author_id,author_name,submitted_by,created_at) VALUES (?1,?2,?3,'user','u1','Alice','alice',?4)",
                params![tid.clone(), format!("req-{t:04}-{c:02}"), format!("Comment {c} on {tid}"), ts + c as i64],
            )
            .await
            .unwrap();
        }
    }
    conn.execute("COMMIT", ()).await.unwrap();
    drop(conn);
    drop(db);
    TursoStore::open(path).await.expect("reopen TursoStore")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn fleet_and_conversation_stmt_cache_16_reader_ab_bench() {
    let dir = fast_tempdir();
    let fleet_path = dir.path().join("control.db");
    let def_path = dir.path().join("definitions.db");

    let fleet = Arc::new(seed_fleet_db(&fleet_path).await);
    let store = Arc::new(seed_definitions_db(&def_path).await);

    // 1. Equivalence & sanity verification on every upgraded hot path
    let op = fleet.get_operator("op-042").await.unwrap().expect("op-042");
    assert_eq!(op.name, "Operator 42");
    let def = fleet
        .definition("capability_target", "cap-017")
        .await
        .unwrap()
        .expect("cap-017");
    assert_eq!(def["target"], "agent/worker-17");
    let active = fleet.active_execution_count().await.unwrap();
    assert_eq!(active, (EXECUTIONS / 20 * 2) as u64);

    let sess = store
        .get_session("sess-0042")
        .await
        .unwrap()
        .expect("sess-0042");
    assert_eq!(sess.title.as_deref(), Some("Session 42"));
    let msgs = store.load_messages("sess-0042").await.unwrap();
    assert_eq!(msgs.len(), MSGS_PER_SESSION);
    let evs = store.events_after("sess-0042", 0).await.unwrap();
    assert_eq!(evs.len(), EVENTS_PER_SESSION);
    let bgs = store.list_bg_shells("sess-0042").await.unwrap();
    assert_eq!(bgs.len(), 1);
    let todo = store.get_todo("pt-0042").await.unwrap().expect("pt-0042");
    assert_eq!(todo.title, "Todo 42");
    let page = store
        .todo_comments("pt-0042", CommentQuery::default())
        .await
        .unwrap()
        .expect("comments");
    assert_eq!(page.comments.len(), COMMENTS_PER_TODO);

    let ops_per_worker: usize = if cfg!(debug_assertions) { 12 } else { 100 };
    let total_ops = CONCURRENCY * ops_per_worker;

    // 2. Old baseline: 16 concurrent tasks opening fresh uncached connections / serialized behind 1 connection
    // executing the exact same 6 real SQL + JSON workloads (pre-03-1/13-1 architecture).
    let raw_fleet_db = turso::Builder::new_local(fleet_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let raw_def_db = turso::Builder::new_local(def_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let raw_fleet_conn = Arc::new(Mutex::new(raw_fleet_db.connect().unwrap()));
    let raw_def_conn = Arc::new(Mutex::new(raw_def_db.connect().unwrap()));

    let t_old = Instant::now();
    let mut old_handles = Vec::with_capacity(CONCURRENCY);
    for w in 0..CONCURRENCY {
        let fc = Arc::clone(&raw_fleet_conn);
        let dc = Arc::clone(&raw_def_conn);
        old_handles.push(tokio::spawn(async move {
            let mut lats = Vec::with_capacity(ops_per_worker);
            for i in 0..ops_per_worker {
                let k = w * ops_per_worker + i;
                let t0 = Instant::now();
                match k % 6 {
                    0 => {
                        let c = fc.lock().await;
                        let mut r = c
                            .query("SELECT body FROM fleet_definitions WHERE kind = ?1 AND id = ?2", params!["node_operator", format!("op-{:03}", k % OPERATORS)])
                            .await
                            .unwrap();
                        let body: String = r.next().await.unwrap().unwrap().get(0).unwrap();
                        let _: serde_json::Value = serde_json::from_str(&body).unwrap();
                    }
                    1 => {
                        let c = fc.lock().await;
                        let mut r = c
                            .query("SELECT body FROM fleet_definitions WHERE kind = ?1 AND id = ?2", params!["capability_target", format!("cap-{:03}", k % CAP_DEFS)])
                            .await
                            .unwrap();
                        let body: String = r.next().await.unwrap().unwrap().get(0).unwrap();
                        let _: serde_json::Value = serde_json::from_str(&body).unwrap();
                    }
                    2 => {
                        let c = fc.lock().await;
                        let mut r = c
                            .query("SELECT id,created_at,kind,node_id,status FROM execution_index WHERE id=?1", [format!("exec-{:05}", k % EXECUTIONS)])
                            .await
                            .unwrap();
                        assert!(r.next().await.unwrap().is_some());
                    }
                    3 => {
                        let c = dc.lock().await;
                        let mut r = c
                            .query("SELECT seq, type, payload_json, sse_kind, ts FROM session_events WHERE session_id = ? AND seq > ? ORDER BY seq ASC", params![format!("sess-{:04}", k % SESSIONS), 0_i64])
                            .await
                            .unwrap();
                        while r.next().await.unwrap().is_some() {}
                    }
                    4 => {
                        let c = dc.lock().await;
                        let mut r = c
                            .query("SELECT bg_id, session_id, command, workdir, pid, status, exit_code, output_path, started_at, completed_at, summary FROM bg_shells WHERE session_id = ?1 ORDER BY seq ASC", [format!("sess-{:04}", k % SESSIONS)])
                            .await
                            .unwrap();
                        while r.next().await.unwrap().is_some() {}
                    }
                    _ => {
                        let c = dc.lock().await;
                        let tid = format!("pt-{:04}", k % TODOS);
                        let mut r1 = c.query("SELECT 1 FROM project_todos WHERE id=?", [tid.as_str()]).await.unwrap();
                        assert!(r1.next().await.unwrap().is_some());
                        drop(r1);
                        let mut r2 = c
                            .query("SELECT c.seq,c.todo_id,c.request_id,c.body_md,c.author_kind,c.author_id,c.author_name,c.capability_kind,c.submitted_by,c.execution_id,c.created_at,COALESCE(s.revision,1),COALESCE(s.updated_at,c.created_at),s.original_body_md FROM project_todo_comments c LEFT JOIN project_todo_comment_state s ON s.seq=c.seq WHERE c.todo_id=? AND c.seq>? ORDER BY c.seq DESC LIMIT ?", params![tid.as_str(), 0_i64, 51_i64])
                            .await
                            .unwrap();
                        while r2.next().await.unwrap().is_some() {}
                    }
                }
                lats.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            lats
        }));
    }
    let mut old_lats = Vec::with_capacity(total_ops);
    for h in old_handles {
        old_lats.extend(h.await.unwrap());
    }
    let old_elapsed_s = t_old.elapsed().as_secs_f64();
    old_lats.sort_by(|a, b| a.total_cmp(b));
    let old_qps = total_ops as f64 / old_elapsed_s.max(1e-9);
    let old_p99 = percentile(&old_lats, 0.99);
    drop(raw_fleet_conn);
    drop(raw_def_conn);
    drop(raw_fleet_db);
    drop(raw_def_db);

    // 3. New optimized: 16 concurrent readers hitting pooled FleetStore + TursoStore with LRU statement cache
    for i in 0..CONCURRENCY {
        let _ = fleet
            .get_operator(&format!("op-{:03}", i % OPERATORS))
            .await
            .unwrap();
        let _ = fleet
            .definition("capability_target", &format!("cap-{:03}", i % CAP_DEFS))
            .await
            .unwrap();
        let _ = fleet
            .index(&format!("exec-{:05}", i % EXECUTIONS))
            .await
            .unwrap();
        let _ = store
            .events_after(&format!("sess-{:04}", i % SESSIONS), 0)
            .await
            .unwrap();
        let _ = store
            .list_bg_shells(&format!("sess-{:04}", i % SESSIONS))
            .await
            .unwrap();
        let _ = store
            .todo_comments(&format!("pt-{:04}", i % TODOS), CommentQuery::default())
            .await
            .unwrap();
    }

    let t_new = Instant::now();
    let mut new_handles = Vec::with_capacity(CONCURRENCY);
    for w in 0..CONCURRENCY {
        let fl = Arc::clone(&fleet);
        let st = Arc::clone(&store);
        new_handles.push(tokio::spawn(async move {
            let mut lats = Vec::with_capacity(ops_per_worker);
            for i in 0..ops_per_worker {
                let k = w * ops_per_worker + i;
                let t0 = Instant::now();
                match k % 6 {
                    0 => {
                        assert!(fl
                            .get_operator(&format!("op-{:03}", k % OPERATORS))
                            .await
                            .unwrap()
                            .is_some());
                    }
                    1 => {
                        assert!(fl
                            .definition("capability_target", &format!("cap-{:03}", k % CAP_DEFS))
                            .await
                            .unwrap()
                            .is_some());
                    }
                    2 => {
                        assert!(fl
                            .index(&format!("exec-{:05}", k % EXECUTIONS))
                            .await
                            .unwrap()
                            .is_some());
                    }
                    3 => {
                        assert!(!st
                            .events_after(&format!("sess-{:04}", k % SESSIONS), 0)
                            .await
                            .unwrap()
                            .is_empty());
                    }
                    4 => {
                        assert!(!st
                            .list_bg_shells(&format!("sess-{:04}", k % SESSIONS))
                            .await
                            .unwrap()
                            .is_empty());
                    }
                    _ => {
                        assert!(st
                            .todo_comments(&format!("pt-{:04}", k % TODOS), CommentQuery::default())
                            .await
                            .unwrap()
                            .is_some());
                    }
                }
                lats.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            lats
        }));
    }
    let mut new_lats = Vec::with_capacity(total_ops);
    for h in new_handles {
        new_lats.extend(h.await.unwrap());
    }
    let new_elapsed_s = t_new.elapsed().as_secs_f64();
    new_lats.sort_by(|a, b| a.total_cmp(b));
    let new_qps = total_ops as f64 / new_elapsed_s.max(1e-9);
    let new_p99 = percentile(&new_lats, 0.99);

    let qps_speedup = new_qps / old_qps.max(1e-9);
    let p99_speedup = old_p99 / new_p99.max(1e-9);

    let bench = serde_json::json!({
        "dataset": {
            "executions": EXECUTIONS,
            "operators": OPERATORS,
            "capability_targets": CAP_DEFS,
            "sessions": SESSIONS,
            "todos": TODOS,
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
        }
    });
    println!("BENCH_JSON:{bench}");

    let min_speedup = if cfg!(debug_assertions) { 1.5 } else { 3.0 };
    assert!(
        qps_speedup >= min_speedup || p99_speedup >= min_speedup,
        "expected speedup >= {min_speedup}x, got qps={qps_speedup:.2}x p99={p99_speedup:.2}x"
    );
}

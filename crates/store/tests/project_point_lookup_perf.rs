//! Equivalence, EXPLAIN QUERY PLAN, and A/B latency benchmark for O(1) Project point lookups
//! (`get_goal`, `get_initiative`, `list_tags_for_todo`) vs full-table scan baseline.

use std::time::Instant;

use opencoder_store::{project::ProjectStore, TursoStore};

const GOALS: usize = 100;
const INITIATIVES: usize = 500;
const TODOS: usize = 2_000;
const TAGS_PER_TODO: usize = 3;
const DETAIL_BYTES: usize = 10_240;

#[tokio::test]
async fn point_lookup_equivalence_plan_and_ab_speedup() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("project_point_lookup.db");
    let store = TursoStore::open(&db_path).await.unwrap();

    // Seed 100 Goals x 500 Initiatives x 2,000 TODOs x 6,000 Tag Links (10KB detail_md each)
    // inside one transaction so fixture setup completes in <1s without 2,600 fsyncs.
    {
        let db = turso::Builder::new_local(db_path.to_str().unwrap())
            .build()
            .await
            .unwrap();
        let conn = db.connect().unwrap();
        let detail = "x".repeat(DETAIL_BYTES);
        let now = 1_700_000_000_000i64;
        conn.execute("BEGIN IMMEDIATE", ()).await.unwrap();
        for g in 0..GOALS {
            let id = format!("pg-{g:04}");
            let title = format!("Goal {g}");
            conn.execute(
                "INSERT INTO project_goals (id, title, detail_md, status, sort_key, created_at, updated_at, current_summary, summary_updated_at) VALUES (?1,?2,?3,'active',?4,?5,?5,'',NULL)",
                turso::params![id.as_str(), title.as_str(), detail.as_str(), g as i64, now + g as i64],
            )
            .await
            .unwrap();
        }
        for i in 0..INITIATIVES {
            let id = format!("pi-{i:04}");
            let goal_id = format!("pg-{:04}", i % GOALS);
            let title = format!("Initiative {i}");
            conn.execute(
                "INSERT INTO project_initiatives (id, goal_id, title, detail_md, sort_key, created_at, updated_at, current_summary, summary_updated_at) VALUES (?1,?2,?3,?4,?5,?6,?6,'',NULL)",
                turso::params![id.as_str(), goal_id.as_str(), title.as_str(), detail.as_str(), i as i64, now + i as i64],
            )
            .await
            .unwrap();
        }
        for k in 0..TAGS_PER_TODO {
            let id = format!("tag-global-{k}");
            let name = format!("Global Tag {k}");
            conn.execute(
                "INSERT INTO project_tags (id, scope_type, scope_id, name) VALUES (?1, 'global', '', ?2)",
                turso::params![id.as_str(), name.as_str()],
            )
            .await
            .unwrap();
        }
        for t in 0..TODOS {
            let id = format!("pt-{t:05}");
            let init_id = format!("pi-{:04}", t % INITIATIVES);
            let title = format!("Todo {t}");
            let draft = format!("Draft body for todo {t}");
            conn.execute(
                "INSERT INTO project_todos (id, initiative_id, title, draft, plan_md, status, board_status, position, capability_id, agent, executor_kind, executor_ref, executor_spec, active_session_id, created_at, updated_at) VALUES (?1,?2,?3,?4,NULL,'draft','todo',?5,NULL,'act','agent',NULL,NULL,NULL,?6,?6)",
                turso::params![id.as_str(), init_id.as_str(), title.as_str(), draft.as_str(), t as i64, now + t as i64],
            )
            .await
            .unwrap();
            for k in 0..TAGS_PER_TODO {
                let tag_id = format!("tag-global-{k}");
                conn.execute(
                    "INSERT INTO project_todo_tags(todo_id, tag_id) VALUES (?1, ?2)",
                    turso::params![id.as_str(), tag_id.as_str()],
                )
                .await
                .unwrap();
            }
        }
        conn.execute(
            "INSERT INTO project_people (object_kind, object_id, user_name, relation) VALUES ('project','pg-0073','alice','owner'),('project','pg-0073','bob','follower'),('initiative','pi-0389','alice','owner')",
            (),
        )
        .await
        .unwrap();
        conn.execute("COMMIT", ()).await.unwrap();

        // Verify EXPLAIN QUERY PLAN uses index/PK SEARCH without table SCAN for every point lookup.
        let queries = [
            (
                "get_goal",
                "EXPLAIN QUERY PLAN SELECT id, title FROM project_goals WHERE id = 'pg-0050'",
            ),
            (
                "get_initiative",
                "EXPLAIN QUERY PLAN SELECT id, title FROM project_initiatives WHERE id = 'pi-0250'",
            ),
            (
                "list_tags_for_todo",
                "EXPLAIN QUERY PLAN SELECT tag_id FROM project_todo_tags WHERE todo_id = 'pt-01000' ORDER BY tag_id",
            ),
            (
                "people_point_lookup",
                "EXPLAIN QUERY PLAN SELECT object_id,user_name,relation FROM project_people WHERE object_kind='project' AND object_id='pg-0050' ORDER BY user_name",
            ),
        ];
        for (name, sql) in queries {
            let mut rows = conn.query(sql, ()).await.unwrap();
            let mut details = Vec::new();
            while let Some(row) = rows.next().await.unwrap() {
                let detail: String = row.get(3).unwrap_or_default();
                details.push(detail);
            }
            let joined = details.join(" | ");
            assert!(
                joined.contains("SEARCH") && !joined.contains("SCAN"),
                "expected index SEARCH without table SCAN for {name}, got: {joined}"
            );
        }
    }

    let target_goal = "pg-0073";
    let target_init = "pi-0389";
    let target_todo = "pt-01420";

    // 1. Exact equivalence checks (including people hydration + miss)
    let expected_goal = store
        .list_goals()
        .await
        .unwrap()
        .into_iter()
        .find(|g| g.id == target_goal);
    let actual_goal = store.get_goal(target_goal).await.unwrap();
    assert_eq!(
        actual_goal
            .as_ref()
            .map(|g| (&g.id, &g.title, &g.detail_md, &g.people)),
        expected_goal
            .as_ref()
            .map(|g| (&g.id, &g.title, &g.detail_md, &g.people))
    );
    assert_eq!(
        actual_goal
            .as_ref()
            .unwrap()
            .people
            .owner_user_name
            .as_deref(),
        Some("alice")
    );
    assert_eq!(
        actual_goal.as_ref().unwrap().people.follower_user_names,
        vec!["bob".to_string()]
    );
    assert!(store.get_goal("pg-missing").await.unwrap().is_none());

    let expected_init = store
        .list_initiatives(None)
        .await
        .unwrap()
        .into_iter()
        .find(|i| i.id == target_init);
    let actual_init = store.get_initiative(target_init).await.unwrap();
    assert_eq!(
        actual_init
            .as_ref()
            .map(|i| (&i.id, &i.title, &i.detail_md, &i.people)),
        expected_init
            .as_ref()
            .map(|i| (&i.id, &i.title, &i.detail_md, &i.people))
    );
    assert_eq!(
        actual_init
            .as_ref()
            .unwrap()
            .people
            .owner_user_name
            .as_deref(),
        Some("alice")
    );
    assert!(store.get_initiative("pi-missing").await.unwrap().is_none());

    let expected_tags: Vec<String> = store
        .list_todo_tags()
        .await
        .unwrap()
        .into_iter()
        .filter(|link| link.todo_id == target_todo)
        .map(|link| link.tag_id)
        .collect();
    let actual_tags = store.list_tags_for_todo(target_todo).await.unwrap();
    assert_eq!(actual_tags, expected_tags);
    assert_eq!(actual_tags.len(), TAGS_PER_TODO);
    assert!(store
        .list_tags_for_todo("pt-missing")
        .await
        .unwrap()
        .is_empty());

    // 2. Warmup statement cache across all 16 pooled reader connections
    for _ in 0..32 {
        let _ = store.get_goal(target_goal).await.unwrap();
        let _ = store.get_initiative(target_init).await.unwrap();
        let _ = store.list_tags_for_todo(target_todo).await.unwrap();
    }

    // 3. A/B benchmark
    let old_iters = 20u32;
    let new_iters = 200u32;

    let t0 = Instant::now();
    for _ in 0..old_iters {
        let g = store
            .list_goals()
            .await
            .unwrap()
            .into_iter()
            .find(|r| r.id == target_goal);
        assert!(g.is_some());
    }
    let old_goal_ms = t0.elapsed().as_secs_f64() * 1000.0 / old_iters as f64;

    let t0 = Instant::now();
    for _ in 0..new_iters {
        let g = store.get_goal(target_goal).await.unwrap();
        assert!(g.is_some());
    }
    let new_goal_ms = t0.elapsed().as_secs_f64() * 1000.0 / new_iters as f64;

    let t0 = Instant::now();
    for _ in 0..old_iters {
        let i = store
            .list_initiatives(None)
            .await
            .unwrap()
            .into_iter()
            .find(|r| r.id == target_init);
        assert!(i.is_some());
    }
    let old_init_ms = t0.elapsed().as_secs_f64() * 1000.0 / old_iters as f64;

    let t0 = Instant::now();
    for _ in 0..new_iters {
        let i = store.get_initiative(target_init).await.unwrap();
        assert!(i.is_some());
    }
    let new_init_ms = t0.elapsed().as_secs_f64() * 1000.0 / new_iters as f64;

    let t0 = Instant::now();
    for _ in 0..old_iters {
        let tags: Vec<_> = store
            .list_todo_tags()
            .await
            .unwrap()
            .into_iter()
            .filter(|l| l.todo_id == target_todo)
            .collect();
        assert_eq!(tags.len(), TAGS_PER_TODO);
    }
    let old_tags_ms = t0.elapsed().as_secs_f64() * 1000.0 / old_iters as f64;

    let t0 = Instant::now();
    for _ in 0..new_iters {
        let tags = store.list_tags_for_todo(target_todo).await.unwrap();
        assert_eq!(tags.len(), TAGS_PER_TODO);
    }
    let new_tags_ms = t0.elapsed().as_secs_f64() * 1000.0 / new_iters as f64;

    let goal_speedup = old_goal_ms / new_goal_ms.max(1e-6);
    let init_speedup = old_init_ms / new_init_ms.max(1e-6);
    let tags_speedup = old_tags_ms / new_tags_ms.max(1e-6);

    let old_total_ms = old_goal_ms + old_init_ms + old_tags_ms;
    let new_total_ms = new_goal_ms + new_init_ms + new_tags_ms;
    let combined_speedup = old_total_ms / new_total_ms.max(1e-6);

    let bench = serde_json::json!({
        "dataset": {
            "goals": GOALS,
            "initiatives": INITIATIVES,
            "todos": TODOS,
            "tag_links": TODOS * TAGS_PER_TODO,
            "detail_bytes": DETAIL_BYTES,
        },
        "goal": {
            "old_ms": (old_goal_ms * 10000.0).round() / 10000.0,
            "new_ms": (new_goal_ms * 10000.0).round() / 10000.0,
            "speedup": (goal_speedup * 100.0).round() / 100.0,
        },
        "initiative": {
            "old_ms": (old_init_ms * 10000.0).round() / 10000.0,
            "new_ms": (new_init_ms * 10000.0).round() / 10000.0,
            "speedup": (init_speedup * 100.0).round() / 100.0,
        },
        "todo_tags": {
            "old_ms": (old_tags_ms * 10000.0).round() / 10000.0,
            "new_ms": (new_tags_ms * 10000.0).round() / 10000.0,
            "speedup": (tags_speedup * 100.0).round() / 100.0,
        },
        "combined": {
            "old_ms": (old_total_ms * 10000.0).round() / 10000.0,
            "new_ms": (new_total_ms * 10000.0).round() / 10000.0,
            "speedup": (combined_speedup * 100.0).round() / 100.0,
        },
    });
    println!("BENCH_JSON:{bench}");

    let min_goal = if cfg!(debug_assertions) { 3.0 } else { 5.0 };
    let min_major = if cfg!(debug_assertions) { 5.0 } else { 20.0 };
    assert!(
        goal_speedup >= min_goal,
        "goal point lookup speedup {goal_speedup:.2}x < {min_goal}x (old={old_goal_ms:.4}ms new={new_goal_ms:.4}ms)"
    );
    assert!(
        init_speedup >= min_major,
        "initiative point lookup speedup {init_speedup:.2}x < {min_major}x (old={old_init_ms:.4}ms new={new_init_ms:.4}ms)"
    );
    assert!(
        tags_speedup >= min_major,
        "todo_tags point lookup speedup {tags_speedup:.2}x < {min_major}x (old={old_tags_ms:.4}ms new={new_tags_ms:.4}ms)"
    );
    assert!(
        combined_speedup >= min_major,
        "combined point lookup speedup {combined_speedup:.2}x < {min_major}x"
    );
    if !cfg!(debug_assertions) {
        assert!(new_goal_ms < 0.25, "new_goal_ms={new_goal_ms:.4}");
        assert!(new_init_ms < 0.25, "new_init_ms={new_init_ms:.4}");
        assert!(new_tags_ms < 0.25, "new_tags_ms={new_tags_ms:.4}");
    }
}

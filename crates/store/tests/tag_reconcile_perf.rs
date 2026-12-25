//! Equivalence and A/B latency benchmark for O(N) `reconcile_links` and O(1) single-TODO
//! tag updates (`patch_todo_tagged`) at 2,000 TODOs x 6,000 Tag Links scale.

use std::collections::BTreeSet;
use std::time::Instant;

use opencoder_store::{
    project::{
        tags::{available_tags, reconcile_links},
        ProjectStore, ProjectTag, ProjectTodoTag,
    },
    ProjectInitiativeRecord, ProjectTodoPatch, ProjectTodoRecord, ProjectTodoStatus, TursoStore,
};

const GOALS: usize = 20;
const INITIATIVES: usize = 200;
const TODOS: usize = 4_000;
const GLOBAL_TAGS: usize = 20;
const PROJECT_TAGS_PER_GOAL: usize = 5;
const INIT_TAGS_PER_INIT: usize = 1;
const LINKS_PER_TODO: usize = 3;
const DRAFT_BYTES: usize = 4_096;

/// Exact reference copy of the legacy O(T * L * G) `reconcile_links` algorithm for A/B comparison.
fn legacy_reconcile_links(
    previous_tags: &[ProjectTag],
    tags: &[ProjectTag],
    initiatives: &[ProjectInitiativeRecord],
    todos: &[ProjectTodoRecord],
    links: &[ProjectTodoTag],
) -> Vec<ProjectTodoTag> {
    let mut result = BTreeSet::new();
    for todo in todos {
        let initiative = initiatives
            .iter()
            .find(|i| Some(&i.id) == todo.initiative_id.as_ref());
        let available = available_tags(tags, initiative);
        for link in links.iter().filter(|link| link.todo_id == todo.id) {
            let source = tags
                .iter()
                .find(|tag| tag.id == link.tag_id)
                .or_else(|| previous_tags.iter().find(|tag| tag.id == link.tag_id));
            if let Some(tag) =
                source.and_then(|source| available.iter().find(|tag| tag.name == source.name))
            {
                result.insert((todo.id.clone(), tag.id.clone()));
            }
        }
    }
    result
        .into_iter()
        .map(|(todo_id, tag_id)| ProjectTodoTag { todo_id, tag_id })
        .collect()
}

type TagFixtures = (
    Vec<ProjectTag>,
    Vec<ProjectTag>,
    Vec<ProjectInitiativeRecord>,
    Vec<ProjectTodoRecord>,
    Vec<ProjectTodoTag>,
);

fn build_fixtures() -> TagFixtures {
    let now = 1_700_000_000_000i64;
    let mut initiatives = Vec::with_capacity(INITIATIVES);
    for i in 0..INITIATIVES {
        initiatives.push(ProjectInitiativeRecord {
            summary: Default::default(),
            people: Default::default(),
            id: format!("pi-{i:04}"),
            goal_id: Some(format!("pg-{:03}", i % GOALS)),
            title: format!("Init {i}"),
            detail_md: None,
            sort: i as i64,
            created_at: now + i as i64,
            updated_at: now + i as i64,
        });
    }

    let mut tags = Vec::new();
    for g in 0..GLOBAL_TAGS {
        tags.push(ProjectTag {
            id: format!("tag-g-{g:02}"),
            scope_type: "global".into(),
            scope_id: String::new(),
            name: format!("shared-{g:02}"),
        });
    }
    for goal in 0..GOALS {
        for p in 0..PROJECT_TAGS_PER_GOAL {
            tags.push(ProjectTag {
                id: format!("tag-p-{goal:03}-{p}"),
                scope_type: "project".into(),
                scope_id: format!("pg-{goal:03}"),
                // Shadows global shared-00..shared-04 inside this project.
                name: format!("shared-{p:02}"),
            });
        }
    }
    for i in 0..INITIATIVES {
        for k in 0..INIT_TAGS_PER_INIT {
            tags.push(ProjectTag {
                id: format!("tag-i-{i:04}-{k}"),
                scope_type: "initiative".into(),
                scope_id: format!("pi-{i:04}"),
                name: format!("init-local-{k}"),
            });
        }
    }

    // Previous tags include a deleted tag whose name maps back to global shared-05.
    let mut previous_tags = tags.clone();
    previous_tags.push(ProjectTag {
        id: "tag-deleted-legacy".into(),
        scope_type: "global".into(),
        scope_id: String::new(),
        name: "shared-05".into(),
    });

    let mut todos = Vec::with_capacity(TODOS);
    let mut links = Vec::with_capacity(TODOS * LINKS_PER_TODO);
    for t in 0..TODOS {
        let init_idx = t % INITIATIVES;
        let init_id = if t % 20 == 0 {
            None
        } else {
            Some(format!("pi-{init_idx:04}"))
        };
        let todo_id = format!("pt-{t:05}");
        todos.push(ProjectTodoRecord {
            people: Default::default(),
            id: todo_id.clone(),
            initiative_id: init_id.clone(),
            title: format!("Todo {t}"),
            draft: String::new(),
            plan_md: None,
            status: ProjectTodoStatus::Draft,
            board_status: "todo".into(),
            position: t as i64,
            capability_id: None,
            agent: "act".into(),
            executor_kind: Default::default(),
            executor_ref: None,
            executor_spec: None,
            active_session_id: None,
            created_at: now + t as i64,
            updated_at: now + t as i64,
        });
        links.push(ProjectTodoTag {
            todo_id: todo_id.clone(),
            tag_id: "tag-g-00".into(),
        });
        links.push(ProjectTodoTag {
            todo_id: todo_id.clone(),
            tag_id: "tag-deleted-legacy".into(),
        });
        links.push(ProjectTodoTag {
            todo_id,
            tag_id: if init_id.is_some() {
                format!("tag-i-{init_idx:04}-0")
            } else {
                "tag-g-07".into()
            },
        });
    }
    (previous_tags, tags, initiatives, todos, links)
}

#[tokio::test]
async fn tag_reconcile_equivalence_and_ab_speedup() {
    let (previous_tags, tags, initiatives, todos, links) = build_fixtures();

    // 1. Exact item-for-item equivalence check at full 2,000 TODO x 6,000 links scale
    let legacy_out = legacy_reconcile_links(&previous_tags, &tags, &initiatives, &todos, &links);
    let fast_out = reconcile_links(&previous_tags, &tags, &initiatives, &todos, &links);
    assert_eq!(
        fast_out, legacy_out,
        "O(N) reconcile_links must match legacy output byte-for-byte"
    );

    // 2. Pure algorithm A/B benchmark
    let old_alg_iters = 2u32;
    let new_alg_iters = 50u32;
    let t0 = Instant::now();
    for _ in 0..old_alg_iters {
        let out = legacy_reconcile_links(&previous_tags, &tags, &initiatives, &todos, &links);
        assert_eq!(out.len(), legacy_out.len());
    }
    let old_alg_ms = t0.elapsed().as_secs_f64() * 1000.0 / old_alg_iters as f64;

    let t0 = Instant::now();
    for _ in 0..new_alg_iters {
        let out = reconcile_links(&previous_tags, &tags, &initiatives, &todos, &links);
        assert_eq!(out.len(), legacy_out.len());
    }
    let new_alg_ms = t0.elapsed().as_secs_f64() * 1000.0 / new_alg_iters as f64;
    let alg_speedup = old_alg_ms / new_alg_ms.max(1e-6);

    // 3. End-to-end TursoStore single-TODO tag update A/B benchmark (2,000 TODOs x 6,000 links, 4KB drafts)
    let dir = if std::path::Path::new("/dev/shm").is_dir() {
        tempfile::tempdir_in("/dev/shm").unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let db_path = dir.path().join("tag_reconcile_perf.db");
    let store = TursoStore::open(&db_path).await.unwrap();
    {
        let db = turso::Builder::new_local(db_path.to_str().unwrap())
            .build()
            .await
            .unwrap();
        let conn = db.connect().unwrap();
        let draft = "d".repeat(DRAFT_BYTES);
        let now = 1_700_000_000_000i64;
        conn.execute("BEGIN IMMEDIATE", ()).await.unwrap();
        for g in 0..GOALS {
            let id = format!("pg-{g:03}");
            let title = format!("Goal {g}");
            conn.execute(
                "INSERT INTO project_goals (id, title, detail_md, status, sort_key, created_at, updated_at, current_summary, summary_updated_at) VALUES (?1,?2,?3,'active',?4,?5,?5,'',NULL)",
                turso::params![id.as_str(), title.as_str(), draft.as_str(), g as i64, now],
            )
            .await
            .unwrap();
        }
        for init in &initiatives {
            conn.execute(
                "INSERT INTO project_initiatives (id, goal_id, title, detail_md, sort_key, created_at, updated_at, current_summary, summary_updated_at) VALUES (?1,?2,?3,?4,?5,?6,?6,'',NULL)",
                turso::params![init.id.as_str(), init.goal_id.as_deref(), init.title.as_str(), draft.as_str(), init.sort, now],
            )
            .await
            .unwrap();
        }
        for tag in &tags {
            conn.execute(
                "INSERT INTO project_tags (id, scope_type, scope_id, name) VALUES (?1,?2,?3,?4)",
                turso::params![
                    tag.id.as_str(),
                    tag.scope_type.as_str(),
                    tag.scope_id.as_str(),
                    tag.name.as_str()
                ],
            )
            .await
            .unwrap();
        }
        for todo in &todos {
            conn.execute(
                "INSERT INTO project_todos (id, initiative_id, title, draft, plan_md, status, board_status, position, capability_id, agent, executor_kind, executor_ref, executor_spec, active_session_id, created_at, updated_at) VALUES (?1,?2,?3,?4,NULL,'draft','todo',?5,NULL,'act','agent',NULL,NULL,NULL,?6,?6)",
                turso::params![todo.id.as_str(), todo.initiative_id.as_deref(), todo.title.as_str(), draft.as_str(), todo.position, now],
            )
            .await
            .unwrap();
        }
        for link in &fast_out {
            conn.execute(
                "INSERT INTO project_todo_tags (todo_id, tag_id) VALUES (?1,?2)",
                turso::params![link.todo_id.as_str(), link.tag_id.as_str()],
            )
            .await
            .unwrap();
        }
        conn.execute("COMMIT", ()).await.unwrap();
    }

    let target_todo = "pt-01001";
    let sel_a = vec![
        "tag-g-00".to_string(),
        "tag-g-06".to_string(),
        "tag-i-0001-0".to_string(),
    ];
    let sel_b = vec![
        "tag-g-00".to_string(),
        "tag-g-07".to_string(),
        "tag-i-0001-0".to_string(),
    ];

    // Baseline simulating legacy single-TODO update cost: full list_initiatives + list_todos + 2x list_todo_tags + legacy_reconcile_links + O(L^2) Vec::contains
    let old_e2e_iters = 3u32;
    let t0 = Instant::now();
    for iter in 0..old_e2e_iters {
        let cur_tags = store.list_tags().await.unwrap();
        let cur_inits = store.list_initiatives(None).await.unwrap();
        let cur_todos = store.list_todos(None).await.unwrap();
        let mut old_links = store.list_todo_tags().await.unwrap();
        let desired_sel = if iter % 2 == 0 { &sel_a } else { &sel_b };
        old_links.retain(|l| l.todo_id != target_todo);
        old_links.extend(desired_sel.iter().map(|id| ProjectTodoTag {
            todo_id: target_todo.into(),
            tag_id: id.clone(),
        }));
        let desired = legacy_reconcile_links(&[], &cur_tags, &cur_inits, &cur_todos, &old_links);
        let current = store.list_todo_tags().await.unwrap();
        let _del: usize = current.iter().filter(|l| !desired.contains(l)).count();
        let _ins: usize = desired.iter().filter(|l| !current.contains(l)).count();
    }
    let old_e2e_ms = t0.elapsed().as_secs_f64() * 1000.0 / old_e2e_iters as f64;

    // Warmup new O(1) patch_todo_tagged fast path
    for _ in 0..4 {
        let _ = store
            .patch_todo_tagged(
                target_todo,
                &ProjectTodoPatch::default(),
                Some(&sel_a),
                1_700_000_001_000,
            )
            .await
            .unwrap();
    }

    let new_e2e_iters = 40u32;
    let t0 = Instant::now();
    for iter in 0..new_e2e_iters {
        let sel = if iter % 2 == 0 { &sel_b } else { &sel_a };
        let ok = store
            .patch_todo_tagged(
                target_todo,
                &ProjectTodoPatch::default(),
                Some(sel),
                1_700_000_002_000 + iter as i64,
            )
            .await
            .unwrap();
        assert!(ok);
    }
    let new_e2e_ms = t0.elapsed().as_secs_f64() * 1000.0 / new_e2e_iters as f64;
    let e2e_speedup = old_e2e_ms / new_e2e_ms.max(1e-6);

    // Verify final persisted tags for target_todo resolved shadowed tag-g-00 -> tag-p-001-0
    let final_tags = store.list_tags_for_todo(target_todo).await.unwrap();
    assert_eq!(final_tags, vec!["tag-g-06", "tag-i-0001-0", "tag-p-001-0"]);

    let bench = serde_json::json!({
        "dataset": {
            "goals": GOALS,
            "initiatives": INITIATIVES,
            "todos": TODOS,
            "tags": tags.len(),
            "links": links.len(),
            "draft_bytes": DRAFT_BYTES,
        },
        "reconcile_links_algorithm": {
            "old_ms": (old_alg_ms * 1000.0).round() / 1000.0,
            "new_ms": (new_alg_ms * 1000.0).round() / 1000.0,
            "speedup": (alg_speedup * 100.0).round() / 100.0,
        },
        "single_todo_tag_update_e2e": {
            "old_ms": (old_e2e_ms * 1000.0).round() / 1000.0,
            "new_ms": (new_e2e_ms * 1000.0).round() / 1000.0,
            "speedup": (e2e_speedup * 100.0).round() / 100.0,
        },
    });
    println!("BENCH_JSON:{bench}");

    let min_alg = if cfg!(debug_assertions) { 15.0 } else { 50.0 };
    let min_e2e = if cfg!(debug_assertions) { 15.0 } else { 50.0 };
    assert!(
        alg_speedup >= min_alg,
        "reconcile_links speedup {alg_speedup:.2}x < {min_alg}x (old={old_alg_ms:.3}ms new={new_alg_ms:.3}ms)"
    );
    assert!(
        e2e_speedup >= min_e2e,
        "single-TODO e2e tag update speedup {e2e_speedup:.2}x < {min_e2e}x (old={old_e2e_ms:.3}ms new={new_e2e_ms:.3}ms)"
    );
}

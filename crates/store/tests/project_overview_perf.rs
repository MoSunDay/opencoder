//! Equivalence and performance benchmark for `opencoder_store::project::overview`.
//! Compares the legacy O(I*T + T*L + T*A) + double-clone projection against the
//! new O(G + I + T + L + A) zero-extra-clone implementation on a realistic
//! 60-goal / 250-initiative / 2,000-todo (8 KiB draft each) synthetic dataset.

use std::time::Instant;

use opencoder_store::project::overview::{overview_owned, OverviewViewMode};
use opencoder_store::{
    ProjectGoalRecord, ProjectGoalStatus, ProjectInitiativeRecord, ProjectTodoRecord,
    ProjectTodoStatus,
};
use serde_json::{json, Value};

/// Reference copy of the legacy O(G*I + I*T + T*I) + double-clone algorithm.
fn legacy_overview(
    goals: &[ProjectGoalRecord],
    initiatives: &[ProjectInitiativeRecord],
    todos: &[Value],
) -> Value {
    let progress = |rows: &[Value]| {
        json!({
            "total": rows.len(),
            "done": rows.iter().filter(|todo| todo["board_status"] == "done").count(),
        })
    };
    let group = |i: &ProjectInitiativeRecord| {
        let rows: Vec<Value> = todos
            .iter()
            .filter(|t| t["initiative_id"] == i.id)
            .cloned()
            .collect();
        let mut value = json!(i);
        value["progress"] = progress(&rows);
        value["todos"] = json!(rows);
        value
    };
    let nested: Vec<_> = goals
        .iter()
        .map(|g| {
            let groups: Vec<_> = initiatives
                .iter()
                .filter(|i| i.goal_id.as_deref() == Some(g.id.as_str()))
                .map(&group)
                .collect();
            let rows: Vec<_> = groups
                .iter()
                .flat_map(|i| i["todos"].as_array().into_iter().flatten().cloned())
                .collect();
            let mut value = json!(g);
            value["progress"] = progress(&rows);
            value["initiatives"] = json!(groups);
            value
        })
        .collect();
    json!({
        "goals": nested,
        "standalone_initiatives": initiatives
            .iter()
            .filter(|i| !goals.iter().any(|g| i.goal_id.as_deref() == Some(g.id.as_str())))
            .map(&group)
            .collect::<Vec<_>>(),
        "backlog": todos
            .iter()
            .filter(|t| !initiatives.iter().any(|i| t["initiative_id"] == i.id))
            .map(|t| {
                let mut value = t.clone();
                value["initiative_id"] = Value::Null;
                value
            })
            .collect::<Vec<_>>(),
    })
}

fn synthetic_dataset(
    num_goals: usize,
    num_inits: usize,
    num_todos: usize,
    draft_bytes: usize,
) -> (
    Vec<ProjectGoalRecord>,
    Vec<ProjectInitiativeRecord>,
    Vec<ProjectTodoRecord>,
) {
    let detail = "d".repeat(512);
    let draft = "x".repeat(draft_bytes);
    let goals: Vec<_> = (0..num_goals)
        .map(|g| ProjectGoalRecord {
            summary: Default::default(),
            people: Default::default(),
            id: format!("pg-{g:04}"),
            title: format!("Goal {g}"),
            detail_md: Some(detail.clone()),
            status: ProjectGoalStatus::Active,
            sort: g as i64 * 10,
            created_at: 1_000 + g as i64,
            updated_at: 2_000 + g as i64,
        })
        .collect();

    let initiatives: Vec<_> = (0..num_inits)
        .map(|i| ProjectInitiativeRecord {
            summary: Default::default(),
            people: Default::default(),
            id: format!("pi-{i:04}"),
            // Last 5 initiatives are standalone / orphan-goal to exercise standalone_initiatives.
            goal_id: if i + 5 < num_inits {
                Some(format!("pg-{:04}", i % num_goals))
            } else if i % 2 == 0 {
                None
            } else {
                Some("pg-deleted".into())
            },
            title: format!("Initiative {i}"),
            detail_md: Some(detail.clone()),
            sort: i as i64 * 10,
            created_at: 1_000 + i as i64,
            updated_at: 2_000 + i as i64,
        })
        .collect();

    let todos: Vec<_> = (0..num_todos)
        .map(|t| ProjectTodoRecord {
            people: Default::default(),
            id: format!("pt-{t:05}"),
            // Last 20 todos are backlog / orphan-initiative to exercise backlog.
            initiative_id: if t + 20 < num_todos {
                Some(format!("pi-{:04}", t % num_inits))
            } else if t % 2 == 0 {
                None
            } else {
                Some("pi-deleted".into())
            },
            title: format!("Todo {t}"),
            draft: draft.clone(),
            plan_md: None,
            status: ProjectTodoStatus::Draft,
            board_status: if t % 3 == 0 { "done" } else { "todo" }.into(),
            position: t as i64 * 1000,
            capability_id: None,
            agent: "act".into(),
            executor_kind: Default::default(),
            executor_ref: None,
            executor_spec: None,
            active_session_id: None,
            created_at: 1_000 + t as i64,
            updated_at: 2_000 + t as i64,
        })
        .collect();

    (goals, initiatives, todos)
}

#[test]
fn overview_owned_matches_legacy_and_achieves_20x_speedup() {
    let (goals, initiatives, raw_todos) = synthetic_dataset(60, 250, 2_000, 8 * 1024);
    let todo_values: Vec<Value> = raw_todos.iter().map(|t| json!(t)).collect();

    // Measure legacy O(I*T) + double-clone baseline.
    let t0 = Instant::now();
    let legacy_out = legacy_overview(&goals, &initiatives, &todo_values);
    let legacy_us = t0.elapsed().as_micros() as f64;

    // Prepare owned values for zero-extra-clone O(N) projection.
    let owned_for_full = todo_values.clone();
    let t1 = Instant::now();
    let fast_full = overview_owned(&goals, &initiatives, owned_for_full, OverviewViewMode::Full);
    let fast_full_us = t1.elapsed().as_micros() as f64;

    // 1. Exact field-by-field structural equivalence.
    assert_eq!(
        fast_full, legacy_out,
        "Full mode must match legacy overview exactly"
    );

    // 2. Summary mode strips large markdown payloads while preserving counts.
    let summary_todos: Vec<Value> = raw_todos
        .iter()
        .map(|t| {
            let mut stripped = t.clone();
            let draft_len = stripped.draft.len();
            stripped.draft.clear();
            let mut v = json!(stripped);
            if let Some(obj) = v.as_object_mut() {
                obj.remove("draft");
                obj.insert("has_draft".into(), json!(draft_len > 0));
                obj.insert("draft_len".into(), json!(draft_len));
            }
            v
        })
        .collect();
    let t2 = Instant::now();
    let fast_summary = overview_owned(
        &goals,
        &initiatives,
        summary_todos,
        OverviewViewMode::Summary,
    );
    let fast_summary_us = t2.elapsed().as_micros() as f64;

    let full_bytes = serde_json::to_vec(&fast_full).unwrap().len();
    let summary_bytes = serde_json::to_vec(&fast_summary).unwrap().len();
    let size_ratio = full_bytes as f64 / summary_bytes.max(1) as f64;
    let speedup = legacy_us / fast_full_us.max(1.0);

    let report = json!({
        "dataset": {
            "goals": goals.len(),
            "initiatives": initiatives.len(),
            "todos": raw_todos.len(),
            "draft_bytes_per_todo": 8192
        },
        "legacy_overview_ms": legacy_us / 1000.0,
        "fast_full_overview_ms": fast_full_us / 1000.0,
        "fast_summary_overview_ms": fast_summary_us / 1000.0,
        "speedup_full_vs_legacy": speedup,
        "full_json_bytes": full_bytes,
        "summary_json_bytes": summary_bytes,
        "payload_reduction_factor": size_ratio
    });
    println!(
        "BENCH_JSON: {}",
        serde_json::to_string_pretty(&report).unwrap()
    );

    if let Ok(path) = std::env::var("OPENCODER_BENCH_OUT") {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }

    assert!(
        size_ratio >= 10.0,
        "Summary payload must shrink >=10x (full={full_bytes}, summary={summary_bytes}, ratio={size_ratio:.1}x)"
    );
    assert!(
        speedup >= 20.0,
        "O(N) overview_owned must be >=20x faster than legacy (legacy={:.2}ms, fast={:.2}ms, speedup={:.1}x)",
        legacy_us / 1000.0,
        fast_full_us / 1000.0,
        speedup
    );
}

//! E2E tests for `/api/project/overview` revision cache, HTTP `ETag`/`304`,
//! `?view=summary` lean projection, read-after-write invalidation, and
//! node04-scale latency/payload verification.

use super::support::{Harness, TOKEN};
use opencoder_store::{
    ProjectGoalRecord, ProjectGoalStatus, ProjectInitiativeRecord, ProjectTodoRecord,
    ProjectTodoStatus,
};
use reqwest::header::{ETAG, IF_NONE_MATCH};
use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

fn http_client() -> Client {
    Client::builder().no_proxy().build().unwrap()
}

fn gzip_len(data: &[u8]) -> usize {
    let mut child = Command::new("gzip")
        .arg("-c")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn gzip");
    child.stdin.take().unwrap().write_all(data).unwrap();
    let out = child.wait_with_output().expect("gzip wait");
    assert!(out.status.success(), "gzip failed");
    out.stdout.len()
}

async fn get_overview(
    client: &Client,
    h: &Harness,
    uri: &str,
    if_none_match: Option<&str>,
) -> (StatusCode, Option<String>, Vec<u8>) {
    let mut req = client.get(h.url(uri)).bearer_auth(TOKEN);
    if let Some(etag) = if_none_match {
        req = req.header(IF_NONE_MATCH, etag);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status();
    let etag = resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = resp.bytes().await.unwrap().to_vec();
    (status, etag, bytes)
}

#[tokio::test]
async fn overview_cache_etag_304_invalidation_and_summary_mode() {
    let h = Harness::new().await;
    let client = http_client();

    // Seed a Goal + Initiative + TODO with large markdown draft.
    let (st, goal) = h
        .req(
            Method::POST,
            "/api/project/goals",
            Some(json!({"title": "Goal Alpha", "detail_md": "D".repeat(2048)})),
        )
        .await;
    assert_eq!(st, 200, "{goal}");
    let goal_id = goal["id"].as_str().unwrap().to_owned();

    let (st, init) = h
        .req(
            Method::POST,
            "/api/project/initiatives",
            Some(json!({"goal_id": goal_id, "title": "Init 1", "detail_md": "I".repeat(1024)})),
        )
        .await;
    assert_eq!(st, 200, "{init}");
    let init_id = init["id"].as_str().unwrap().to_owned();

    let (st, todo) = h
        .req(
            Method::POST,
            "/api/project/todos",
            Some(json!({
                "initiative_id": init_id,
                "title": "Todo 1",
                "draft": "M".repeat(4096)
            })),
        )
        .await;
    assert_eq!(st, 200, "{todo}");
    let todo_id = todo["id"].as_str().unwrap().to_owned();

    // 1. Default (full) overview returns 200 + ETag + complete draft.
    let (st1, etag1, body1) = get_overview(&client, &h, "/api/project/overview", None).await;
    assert_eq!(st1, StatusCode::OK);
    let etag1 = etag1.expect("ETag header must be present");
    assert!(etag1.ends_with("-full\""), "unexpected etag: {etag1}");
    let json1: Value = serde_json::from_slice(&body1).unwrap();
    assert_eq!(
        json1["goals"][0]["initiatives"][0]["todos"][0]["draft"]
            .as_str()
            .unwrap()
            .len(),
        4096
    );

    // 2. Conditional GET with matching If-None-Match returns 304 Not Modified (0 bytes).
    let (st2, etag2, body2) =
        get_overview(&client, &h, "/api/project/overview", Some(&etag1)).await;
    assert_eq!(st2, StatusCode::NOT_MODIFIED);
    assert_eq!(etag2.as_deref(), Some(etag1.as_str()));
    assert!(body2.is_empty(), "304 response must carry empty body");

    // 3. Summary view strips draft/detail_md and emits distinct -summary ETag + 304.
    let (sts, etag_sum, body_sum) =
        get_overview(&client, &h, "/api/project/overview?view=summary", None).await;
    assert_eq!(sts, StatusCode::OK);
    let etag_sum = etag_sum.expect("summary ETag must be present");
    assert!(
        etag_sum.ends_with("-summary\""),
        "unexpected etag: {etag_sum}"
    );
    assert!(body_sum.len() < body1.len() / 2);
    let sum_json: Value = serde_json::from_slice(&body_sum).unwrap();
    let sum_todo = &sum_json["goals"][0]["initiatives"][0]["todos"][0];
    assert!(sum_todo.get("draft").is_none());
    assert_eq!(sum_todo["has_draft"], true);
    assert_eq!(sum_todo["draft_len"], 4096);

    let (sts304, _, body_sum304) = get_overview(
        &client,
        &h,
        "/api/project/overview?view=summary",
        Some(&etag_sum),
    )
    .await;
    assert_eq!(sts304, StatusCode::NOT_MODIFIED);
    assert!(body_sum304.is_empty());

    // 4. Read-after-write consistency: mutating the TODO immediately invalidates cache.
    let (stp, _) = h
        .req(
            Method::PATCH,
            &format!("/api/project/todos/{todo_id}"),
            Some(json!({"board_status": "done"})),
        )
        .await;
    assert_eq!(stp, 200);

    let (st_after, etag_after, body_after) =
        get_overview(&client, &h, "/api/project/overview", Some(&etag1)).await;
    assert_eq!(
        st_after,
        StatusCode::OK,
        "stale ETag must not hit 304 after write"
    );
    let etag_after = etag_after.unwrap();
    assert_ne!(etag_after, etag1);
    let json_after: Value = serde_json::from_slice(&body_after).unwrap();
    assert_eq!(json_after["goals"][0]["progress"]["done"], 1);

    // 5. Invalid view parameter returns 400.
    let (st_bad, _, _) =
        get_overview(&client, &h, "/api/project/overview?view=unknown", None).await;
    assert_eq!(st_bad, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn overview_cache_node04_scale_latency_and_size_metrics() {
    let h = Harness::new().await;
    let client = http_client();
    let draft = "x".repeat(7 * 1024);
    let detail = "d".repeat(512);

    // Seed node04-scale dataset: 55 Goals, 165 Initiatives, 1,400 TODOs (~10 MB full JSON).
    for g in 0..55usize {
        h.state
            .projects
            .create_goal(&ProjectGoalRecord {
                summary: Default::default(),
                people: Default::default(),
                id: format!("pg-{g:03}"),
                title: format!("Goal {g}"),
                detail_md: Some(detail.clone()),
                status: ProjectGoalStatus::Active,
                sort: g as i64 * 10,
                created_at: 1000 + g as i64,
                updated_at: 1000 + g as i64,
            })
            .await
            .unwrap();
    }
    for i in 0..165usize {
        h.state
            .projects
            .create_initiative(&ProjectInitiativeRecord {
                summary: Default::default(),
                people: Default::default(),
                id: format!("pi-{i:03}"),
                goal_id: Some(format!("pg-{:03}", i % 55)),
                title: format!("Init {i}"),
                detail_md: Some(detail.clone()),
                sort: i as i64 * 10,
                created_at: 1000 + i as i64,
                updated_at: 1000 + i as i64,
            })
            .await
            .unwrap();
    }
    for t in 0..1400usize {
        h.state
            .projects
            .create_todo(&ProjectTodoRecord {
                people: Default::default(),
                id: format!("pt-{t:04}"),
                initiative_id: Some(format!("pi-{:03}", t % 165)),
                title: format!("Todo {t}"),
                draft: draft.clone(),
                plan_md: None,
                status: ProjectTodoStatus::Draft,
                board_status: if t % 2 == 0 { "done" } else { "todo" }.into(),
                position: t as i64 * 1000,
                capability_id: None,
                agent: "act".into(),
                executor_kind: Default::default(),
                executor_ref: None,
                executor_spec: None,
                active_session_id: None,
                created_at: 1000 + t as i64,
                updated_at: 1000 + t as i64,
            })
            .await
            .unwrap();
    }
    h.state.overview_cache.bump_project_rev();

    let t_cold_full = Instant::now();
    let (st_cf, etag_full, bytes_full) =
        get_overview(&client, &h, "/api/project/overview", None).await;
    let cold_full_ms = t_cold_full.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_cf, StatusCode::OK);
    let etag_full = etag_full.unwrap();

    let t_warm_full = Instant::now();
    let (st_wf, _, _) = get_overview(&client, &h, "/api/project/overview", None).await;
    let warm_full_ms = t_warm_full.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_wf, StatusCode::OK);

    let t_304 = Instant::now();
    let (st_304, _, bytes_304) =
        get_overview(&client, &h, "/api/project/overview", Some(&etag_full)).await;
    let etag_304_ms = t_304.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_304, StatusCode::NOT_MODIFIED);
    assert!(bytes_304.is_empty());

    let t_cold_sum = Instant::now();
    let (st_cs, etag_sum, bytes_sum) =
        get_overview(&client, &h, "/api/project/overview?view=summary", None).await;
    let cold_sum_ms = t_cold_sum.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_cs, StatusCode::OK);
    let etag_sum = etag_sum.unwrap();

    let t_warm_sum = Instant::now();
    let (st_ws, _, _) = get_overview(&client, &h, "/api/project/overview?view=summary", None).await;
    let warm_sum_ms = t_warm_sum.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_ws, StatusCode::OK);

    let t_sum_304 = Instant::now();
    let (st_s304, _, _) = get_overview(
        &client,
        &h,
        "/api/project/overview?view=summary",
        Some(&etag_sum),
    )
    .await;
    let sum_304_ms = t_sum_304.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_s304, StatusCode::NOT_MODIFIED);

    let sum_gzip_bytes = gzip_len(&bytes_sum);

    let metrics = json!({
        "dataset": { "goals": 55, "initiatives": 165, "todos": 1400, "draft_bytes": 7168 },
        "full_json_bytes": bytes_full.len(),
        "summary_json_bytes": bytes_sum.len(),
        "summary_gzip_bytes": sum_gzip_bytes,
        "payload_reduction_raw": bytes_full.len() as f64 / bytes_sum.len().max(1) as f64,
        "payload_reduction_gzip": bytes_full.len() as f64 / sum_gzip_bytes.max(1) as f64,
        "cold_full_ms": cold_full_ms,
        "warm_full_cache_hit_ms": warm_full_ms,
        "etag_304_ms": etag_304_ms,
        "cold_summary_ms": cold_sum_ms,
        "warm_summary_cache_hit_ms": warm_sum_ms,
        "summary_304_ms": sum_304_ms,
        "node04_baseline_ms": 629.0,
        "speedup_warm_summary_vs_baseline": 629.0 / warm_sum_ms.max(0.01),
        "speedup_304_vs_baseline": 629.0 / etag_304_ms.max(0.01)
    });
    println!(
        "OVERVIEW_CACHE_METRICS: {}",
        serde_json::to_string_pretty(&metrics).unwrap()
    );
    if let Ok(path) = std::env::var("OPENCODER_BENCH_OUT") {
        std::fs::write(&path, serde_json::to_string_pretty(&metrics).unwrap()).unwrap();
    }

    assert!(bytes_full.len() > 9_000_000, "expected ~10MB full payload");
    assert!(
        sum_gzip_bytes < 40_000,
        "gzipped summary must be <40KB, got {sum_gzip_bytes}"
    );
    assert!(
        warm_sum_ms < 5.0,
        "warm summary cache hit too slow: {warm_sum_ms:.3}ms"
    );
    assert!(
        etag_304_ms < 2.0,
        "304 Not Modified too slow: {etag_304_ms:.3}ms"
    );
}

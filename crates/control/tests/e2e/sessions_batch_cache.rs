//! E2E verification & 200-session benchmark for `NodeOperation::BatchSummaries`,
//! control-plane LRU summary cache, mutation invalidation, and legacy fallback.

use super::support::{Harness, TOKEN};
use opencoder_core::fleet::{ExecutionKind, ExecutionStatus, RpcReply};
use reqwest::Client;
use serde_json::{json, Value};
use std::time::Instant;

async fn get_sessions(client: &Client, h: &Harness) -> (u16, Value) {
    let resp = client
        .get(h.url("/api/sessions?kind=agent"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let body: Value = resp.json().await.unwrap();
    (status, body)
}

#[tokio::test]
async fn sessions_batch_rpcs_lru_cache_legacy_fallback_and_bench() {
    let h = Harness::new().await;
    let client = Client::builder().no_proxy().build().unwrap();
    const N: usize = 200;

    for i in 0..N {
        let id = format!("agent-perf-{i:04}");
        h.put_index(&id, ExecutionKind::Agent, ExecutionStatus::Done)
            .await;
        h.node.set_command(
            &id,
            "summary",
            200,
            json!({
                "id": id,
                "title": format!("Session {i}"),
                "task_type": "parent",
                "agent": "act",
                "updated_at": 10_000 + i as i64
            }),
        );
    }

    // 1. Legacy N+1 baseline: simulate older node rejecting BatchSummaries (404).
    h.node
        .set_batch_summaries_override(Some(RpcReply::error(404, "unsupported")));
    h.state.session_summary_cache.clear();
    h.node.reset_summary_rpc_counts();

    let t_legacy = Instant::now();
    let (st_leg, body_leg) = get_sessions(&client, &h).await;
    let legacy_ms = t_legacy.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_leg, 200);
    let legacy_rows = body_leg["sessions"].as_array().unwrap();
    assert_eq!(
        legacy_rows.len(),
        N,
        "legacy fallback must preserve all 200 rows"
    );
    let legacy_single_rpcs = h.node.single_summary_rpc_count();
    assert_eq!(
        legacy_single_rpcs, N,
        "legacy path must issue N=200 single RPCs"
    );

    // 2. Cold BatchSummaries: 200 sessions -> exactly 1 RPC, 0 single RPCs.
    h.node.set_batch_summaries_override(None);
    h.state.session_summary_cache.clear();
    h.node.reset_summary_rpc_counts();

    let t_cold_batch = Instant::now();
    let (st_cb, body_cb) = get_sessions(&client, &h).await;
    let cold_batch_ms = t_cold_batch.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(st_cb, 200);
    let batch_rows = body_cb["sessions"].as_array().unwrap();
    assert_eq!(batch_rows.len(), N);
    assert_eq!(
        batch_rows, legacy_rows,
        "BatchSummaries output must match legacy per-id output identically"
    );
    let cold_batch_rpcs = h.node.batch_summary_rpc_count();
    let cold_single_rpcs = h.node.single_summary_rpc_count();
    assert_eq!(
        cold_batch_rpcs, 1,
        "expected 1 BatchSummaries RPC for 200 sessions"
    );
    assert_eq!(cold_single_rpcs, 0, "expected 0 single summary RPCs");

    // 3. Warm LRU cache hit: 0 RPCs!
    h.node.reset_summary_rpc_counts();
    let mut warm_runs = Vec::with_capacity(5);
    for _ in 0..5 {
        let t_w = Instant::now();
        let (st_w, body_w) = get_sessions(&client, &h).await;
        warm_runs.push(t_w.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(st_w, 200);
        assert_eq!(body_w["sessions"].as_array().unwrap().len(), N);
    }
    let warm_batch_rpcs = h.node.batch_summary_rpc_count();
    let warm_single_rpcs = h.node.single_summary_rpc_count();
    assert_eq!(warm_batch_rpcs, 0, "warm refresh must issue 0 batch RPCs");
    assert_eq!(warm_single_rpcs, 0, "warm refresh must issue 0 single RPCs");
    let warm_min_ms = warm_runs.iter().copied().fold(f64::INFINITY, f64::min);
    let warm_avg_ms = warm_runs.iter().sum::<f64>() / warm_runs.len() as f64;

    // 4. Mutation invalidation: updating title + invalidating triggers 1-item batch refresh.
    h.node.set_command(
        "agent-perf-0000",
        "summary",
        200,
        json!({
            "id": "agent-perf-0000",
            "title": "Renamed Session 0",
            "task_type": "parent",
            "agent": "act",
            "updated_at": 99_999
        }),
    );
    h.state.session_summary_cache.invalidate("agent-perf-0000");
    let (st_after, body_after) = get_sessions(&client, &h).await;
    assert_eq!(st_after, 200);
    assert_eq!(h.node.batch_summary_rpc_count(), 1);
    let renamed = body_after["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "agent-perf-0000")
        .unwrap();
    assert_eq!(renamed["title"], "Renamed Session 0");

    let report = json!({
        "sessions": N,
        "legacy_n_plus_1": {
            "single_rpcs": legacy_single_rpcs,
            "latency_ms": legacy_ms
        },
        "batch_summaries_cold": {
            "batch_rpcs": cold_batch_rpcs,
            "single_rpcs": cold_single_rpcs,
            "rpc_reduction_factor": legacy_single_rpcs as f64 / cold_batch_rpcs as f64,
            "latency_ms": cold_batch_ms
        },
        "lru_cache_warm": {
            "batch_rpcs": warm_batch_rpcs,
            "single_rpcs": warm_single_rpcs,
            "min_latency_ms": warm_min_ms,
            "avg_latency_ms": warm_avg_ms,
            "speedup_vs_legacy": legacy_ms / warm_avg_ms.max(0.01)
        }
    });
    println!(
        "SESSIONS_BATCH_BENCH: {}",
        serde_json::to_string_pretty(&report).unwrap()
    );
    if let Ok(path) = std::env::var("OPENCODER_SESSIONS_BENCH_OUT") {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }
}

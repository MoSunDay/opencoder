//! E2E verification & benchmark for:
//! 1. Push-driven SSE wakeup (`NodeFrame::ExecutionEventNotice` -> `socket.rs` ->
//!    `fanout.rs` -> HTTP SSE) achieving <5ms p50 delivery vs 300–1000ms polling.
//! 2. Event-driven Scheduler zero-idle-scan behavior (`schedules_total == 0` ->
//!    0 scans over idle wait) and instant wakeup on `POST /api/schedules`.

use super::support::{Harness, TOKEN};
use futures::StreamExt;
use opencoder_core::fleet::{ExecutionKind, ExecutionStatus};
use reqwest::Client;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 * p).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[idx]
}

#[tokio::test]
async fn sse_push_wakeup_latency_and_scheduler_zero_idle_scans() {
    let h = Harness::new().await;
    let exec_id = "agent-sse-push-001";
    h.put_index(exec_id, ExecutionKind::Agent, ExecutionStatus::Running)
        .await;
    h.node.set_events(exec_id, vec![], false);

    // 1. Open real HTTP SSE stream to `/api/executions/:id/events`.
    let client = Client::builder().no_proxy().no_gzip().build().unwrap();
    let resp = client
        .get(h.url(&format!("/api/executions/{exec_id}/events?after=0")))
        .bearer_auth(TOKEN)
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let mut stream = resp.bytes_stream();

    // Give the fanout poller a brief moment to register its Notify waiter.
    tokio::time::sleep(Duration::from_millis(25)).await;

    // 2. Push 12 sequential events via real WebSocket ExecutionEventNotice and
    //    measure end-to-end delivery latency (space pushes by 22ms to stay in
    //    leading-edge push window, simulating real token/tool arrival).
    const SAMPLES: usize = 12;
    let mut latencies_ms = Vec::with_capacity(SAMPLES);
    let mut all_events: Vec<Value> = Vec::with_capacity(SAMPLES);
    let mut buf = String::new();

    for seq in 1..=SAMPLES as i64 {
        all_events.push(json!({"seq": seq, "kind": "delta", "text": format!("tok-{seq}")}));
        h.node.set_events(exec_id, all_events.clone(), false);
        let t0 = Instant::now();
        h.node.push_event_notice(exec_id, seq);

        let target = format!("id: {seq}\n");
        let deadline = tokio::time::timeout(Duration::from_secs(2), async {
            while !buf.contains(&target) {
                let chunk = stream.next().await.unwrap().unwrap();
                buf.push_str(&String::from_utf8_lossy(&chunk));
            }
        })
        .await;
        assert!(
            deadline.is_ok(),
            "timed out waiting for pushed SSE seq {seq}"
        );
        latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Finish stream cleanly.
    h.node.set_events(exec_id, all_events, true);
    h.node.push_event_notice(exec_id, SAMPLES as i64 + 1);
    drop(stream);

    latencies_ms.sort_by(|a, b| a.total_cmp(b));
    let p50_ms = percentile(&latencies_ms, 0.50);
    let p99_ms = percentile(&latencies_ms, 0.99);

    // 3. Scheduler zero-idle-scan verification:
    //    Wait for startup scan to settle (schedules_total == 0), then verify
    //    scans_total delta == 0 over an idle window, and wakes instantly on POST.
    tokio::time::timeout(Duration::from_secs(2), async {
        while h.state.lifecycle.scheduler.snapshot().scans_total == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("startup scan");
    let scans_before = h.state.lifecycle.scheduler.snapshot().scans_total;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let scans_after_idle = h.state.lifecycle.scheduler.snapshot().scans_total;
    let idle_scan_delta = scans_after_idle - scans_before;
    assert_eq!(
        idle_scan_delta, 0,
        "scheduler must perform 0 idle scans when schedules_total == 0"
    );

    // Creating a schedule must immediately wake the parked scheduler.
    let resp_create = client
        .post(h.url("/api/schedules"))
        .bearer_auth(TOKEN)
        .json(&json!({
            "id": "sched-wake-test",
            "cron": "0 0 1 1 *",
            "kind": "agent",
            "target": "act",
            "enabled": true,
            "params": {"prompt": "ping"}
        }))
        .send()
        .await
        .unwrap();
    let st_create = resp_create.status().as_u16();
    let body_create: Value = resp_create.json().await.unwrap();
    assert_eq!(st_create, 200, "{body_create}");
    let t_wake = Instant::now();
    tokio::time::timeout(Duration::from_secs(2), async {
        while h.state.lifecycle.scheduler.snapshot().scans_total <= scans_after_idle {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("scheduler must wake immediately after POST /api/schedules");
    let wakeup_ms = t_wake.elapsed().as_secs_f64() * 1000.0;

    let report = json!({
        "sse_push_wakeup": {
            "samples": SAMPLES,
            "baseline_poll_range_ms": [300.0, 1000.0],
            "p50_ms": p50_ms,
            "p99_ms": p99_ms,
            "speedup_vs_300ms_floor": 300.0 / p50_ms.max(0.01),
            "speedup_vs_650ms_mid": 650.0 / p50_ms.max(0.01)
        },
        "scheduler_event_driven": {
            "schedules_total_idle": 0,
            "scans_before_idle": scans_before,
            "scans_after_idle": scans_after_idle,
            "idle_scan_delta": idle_scan_delta,
            "post_schedule_wakeup_ms": wakeup_ms
        }
    });
    println!(
        "SSE_PUSH_SCHEDULER_BENCH: {}",
        serde_json::to_string_pretty(&report).unwrap()
    );
    if let Ok(path) = std::env::var("OPENCODER_SSE_SCHED_OUT") {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }

    assert!(
        p50_ms < 5.0,
        "expected SSE push p50 < 5ms, got {p50_ms:.3}ms"
    );
}

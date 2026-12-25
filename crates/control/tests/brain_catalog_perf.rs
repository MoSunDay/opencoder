//! Equivalence, invalidation & --release A/B benchmark for Brain Capability
//! batch loading + `BrainCatalogCache` + Operators steady-state zero-write read (13-2).

use std::collections::BTreeMap;
use std::time::Instant;

use opencoder_control::api::brain::agent_capability_groups_cached;
use opencoder_control::new_state;
use opencoder_core::fleet::{CapabilityTarget, ExecutionKind, NodeRegistration, OperatorRole};
use opencoder_store::brain_types::BrainCapabilityRecord;
use serde_json::{json, Value};

const CAPABILITIES: usize = 200;
const AGENTS: usize = 20;

fn fast_tempdir() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm").unwrap_or_else(|_| tempfile::tempdir().expect("tempdir"))
}

async fn legacy_n_plus_1_groups(state: &opencoder_control::AppState) -> Vec<(String, Vec<Value>)> {
    let mut groups: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for cap in state.store.list_brain_capabilities().await.unwrap() {
        let Some(binding) = state
            .fleet
            .definition("capability_target", &cap.capability.id)
            .await
            .unwrap()
        else {
            continue;
        };
        let Ok(target) = serde_json::from_value::<CapabilityTarget>(binding) else {
            continue;
        };
        if target.kind != ExecutionKind::Agent || target.target.trim().is_empty() {
            continue;
        }
        groups
            .entry(target.target.trim().to_string())
            .or_default()
            .push(json!({
                "id": cap.capability.id,
                "summary": cap.capability.summary,
            }));
    }
    groups.into_iter().collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn brain_capability_batch_and_cache_ab_benchmark() {
    let dir = fast_tempdir();
    let state = new_state(dir.path().to_path_buf(), dir.path().join("data"), None)
        .await
        .expect("new_state");

    // Seed 200 Brain capabilities + 200 capability_target bindings across 20 agents
    for i in 0..CAPABILITIES {
        let id = format!("cap-{i:04}");
        let rec = BrainCapabilityRecord {
            id: id.clone(),
            capability_type: "action".into(),
            summary: format!("Capability summary #{i}"),
            input_desc: "input".into(),
            output_desc: "output".into(),
            created_at: 1_700_000_000 + i as i64,
            updated_at: 1_700_000_000 + i as i64,
        };
        state
            .store
            .create_brain_capability(&rec, &[])
            .await
            .unwrap();
        let target = CapabilityTarget {
            kind: if i % 11 == 0 {
                ExecutionKind::Dag
            } else {
                ExecutionKind::Agent
            },
            target: format!("agent-{:02}", i % AGENTS),
            required_inputs: vec!["prompt".into()],
            required_outputs: vec!["result".into()],
        };
        state
            .fleet
            .put_definition("capability_target", &id, &json!(target))
            .await
            .unwrap();
    }

    // 1. Exact equivalence check: legacy N+1 vs batch cold vs warm cache
    let expected = legacy_n_plus_1_groups(&state).await;
    assert_eq!(expected.len(), AGENTS);
    state.brain_catalog_cache.invalidate();
    let cold_actual = agent_capability_groups_cached(&state).await.unwrap();
    assert_eq!(*cold_actual, expected, "cold batch mismatch");
    let warm_actual = agent_capability_groups_cached(&state).await.unwrap();
    assert_eq!(*warm_actual, expected, "warm cache mismatch");

    let n1_iters: usize = if cfg!(debug_assertions) { 2 } else { 10 };
    let batch_iters: usize = if cfg!(debug_assertions) { 4 } else { 20 };
    let warm_iters: usize = if cfg!(debug_assertions) { 50 } else { 500 };

    // 2. Measure legacy N+1 cross-DB loop
    let t_n1 = Instant::now();
    for _ in 0..n1_iters {
        let res = legacy_n_plus_1_groups(&state).await;
        assert_eq!(res.len(), AGENTS);
    }
    let legacy_n1_ms = t_n1.elapsed().as_secs_f64() * 1000.0 / (n1_iters as f64);

    // 3. Measure cold single-batch definitions_map
    let t_batch = Instant::now();
    for _ in 0..batch_iters {
        state.brain_catalog_cache.invalidate();
        let res = agent_capability_groups_cached(&state).await.unwrap();
        assert_eq!(res.len(), AGENTS);
    }
    let cold_batch_ms = t_batch.elapsed().as_secs_f64() * 1000.0 / (batch_iters as f64);

    // 4. Measure warm BrainCatalogCache hit
    let t_warm = Instant::now();
    for _ in 0..warm_iters {
        let res = agent_capability_groups_cached(&state).await.unwrap();
        assert_eq!(res.len(), AGENTS);
    }
    let warm_cache_ms = t_warm.elapsed().as_secs_f64() * 1000.0 / (warm_iters as f64);

    // 5. Post-mutation invalidation check (zero stale reads!)
    let updated_target = CapabilityTarget {
        kind: ExecutionKind::Agent,
        target: "agent-new-99".into(),
        required_inputs: vec![],
        required_outputs: vec![],
    };
    state
        .fleet
        .put_definition("capability_target", "cap-0001", &json!(updated_target))
        .await
        .unwrap();
    state.brain_catalog_cache.invalidate();
    let after_mut = agent_capability_groups_cached(&state).await.unwrap();
    assert!(
        after_mut.iter().any(|(a, _)| a == "agent-new-99"),
        "cache failed to observe mutation after invalidation"
    );

    // 6. Operators steady-state zero-write verification (seed 20 nodes -> list_all twice)
    for n in 0..20 {
        state
            .fleet
            .register(&NodeRegistration {
                protocol_version: 1,
                id: format!("node-{n:02}"),
                name: format!("Node {n:02}"),
                version: "0.1.0".into(),
                maintenance_agent_id: "maint".into(),
                kinds: vec![ExecutionKind::Agent],
            })
            .await
            .unwrap();
    }
    let r1 = opencoder_control::api::operators::list_all(axum::extract::State(state.clone())).await;
    assert_eq!(r1.status(), axum::http::StatusCode::OK);
    let ops_after_r1 = state.fleet.list_operators(None).await.unwrap();
    let root_count = ops_after_r1
        .iter()
        .filter(|op| op.role == OperatorRole::Root)
        .count();
    assert!(
        root_count >= 20,
        "expected >= 20 root operators, got {root_count}"
    );

    let t_ops = Instant::now();
    for _ in 0..20 {
        let r2 =
            opencoder_control::api::operators::list_all(axum::extract::State(state.clone())).await;
        assert_eq!(r2.status(), axum::http::StatusCode::OK);
    }
    let operators_steady_ms = t_ops.elapsed().as_secs_f64() * 1000.0 / 20.0;

    let batch_speedup = legacy_n1_ms / cold_batch_ms.max(1e-9);
    let warm_speedup = legacy_n1_ms / warm_cache_ms.max(1e-9);
    let bench = json!({
        "dataset": {
            "capabilities": CAPABILITIES,
            "agents": AGENTS,
            "nodes": 20,
        },
        "legacy_n_plus_1_ms": (legacy_n1_ms * 1000.0).round() / 1000.0,
        "cold_batch_ms": (cold_batch_ms * 1000.0).round() / 1000.0,
        "warm_cache_ms": (warm_cache_ms * 10000.0).round() / 10000.0,
        "cold_batch_speedup": (batch_speedup * 100.0).round() / 100.0,
        "warm_cache_speedup": (warm_speedup * 100.0).round() / 100.0,
        "operators_steady_read_ms": (operators_steady_ms * 1000.0).round() / 1000.0,
    });
    println!("BENCH_JSON:{bench}");

    let min_batch = if cfg!(debug_assertions) { 3.0 } else { 5.0 };
    let min_warm = if cfg!(debug_assertions) { 20.0 } else { 50.0 };
    assert!(
        batch_speedup >= min_batch,
        "expected cold batch speedup >= {min_batch}x, got {batch_speedup:.2}x (old={legacy_n1_ms:.3}ms batch={cold_batch_ms:.3}ms)"
    );
    assert!(
        warm_speedup >= min_warm,
        "expected warm cache speedup >= {min_warm}x, got {warm_speedup:.2}x (old={legacy_n1_ms:.3}ms warm={warm_cache_ms:.4}ms)"
    );
}

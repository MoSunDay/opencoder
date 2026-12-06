//! Heartbeat snapshots carry the per-report memory probe; the stored baseline
//! stays unknown so a failed probe never echoes a stale reading. Availability
//! moves with host activity, so only its presence and bounds are asserted.
use super::*;

#[tokio::test]
async fn heartbeat_snapshot_carries_the_probed_memory_pair_per_report() {
    let root = tempfile::tempdir().unwrap();
    let host = Host::open(&root.path().join("host"), "node".into(), "test".into(), 1)
        .await
        .unwrap();
    assert_eq!(host.snapshot.read().unwrap().memory_capacity_bytes, None);
    let probed = opencoder_node::fleet::memory::probe();
    let first = host.snapshot();
    let second = host.snapshot();
    assert_eq!(
        first.memory_capacity_bytes,
        probed.map(|(capacity, _)| capacity),
        "capacity is stable and reported verbatim"
    );
    assert_eq!(first.memory_available_bytes.is_some(), probed.is_some());
    assert!(first
        .memory_available_bytes
        .zip(first.memory_capacity_bytes)
        .is_none_or(|(available, capacity)| capacity > 0 && available <= capacity));
    assert!(second.sequence > first.sequence, "one sequence per report");
    assert_eq!(host.snapshot.read().unwrap().sequence, 0);
    assert_eq!(host.snapshot.read().unwrap().memory_available_bytes, None);
}

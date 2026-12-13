use super::{ExecutionKind, NodeView, STALE_MS};

/// Weighted-load weights: CPU stays dominant, memory breaks CPU near-ties.
pub const CPU_WEIGHT: f64 = 0.7;
pub const MEMORY_WEIGHT: f64 = 0.3;

/// CPU-normalized projected load. The reservation closes the selection/ack race.
pub fn load(node: &NodeView) -> Option<f64> {
    let s = node.snapshot.as_ref()?;
    if !s.cpu_capacity.is_finite() || s.cpu_capacity <= 0.0 {
        return None;
    }
    Some((s.active_agent_loops.saturating_add(node.reserved_loops)) as f64 / s.cpu_capacity)
}

/// Fraction of the reported memory in use. `None` when the node did not
/// report both fields (older node, failed probe) or the capacity is zero.
pub fn memory_load(node: &NodeView) -> Option<f64> {
    let s = node.snapshot.as_ref()?;
    let capacity = s.memory_capacity_bytes?;
    let available = s.memory_available_bytes?;
    if capacity == 0 {
        return None;
    }
    Some(1.0 - available.min(capacity) as f64 / capacity as f64)
}

/// Weighted load over the dimensions the node actually reported. Unknown
/// memory is not zero pressure: such a node is compared on CPU load alone,
/// so it neither wins nor loses purely for being unknown.
pub fn score(node: &NodeView) -> Option<f64> {
    let cpu = load(node)?;
    Some(match memory_load(node) {
        Some(memory) => CPU_WEIGHT * cpu + MEMORY_WEIGHT * memory,
        None => cpu,
    })
}

/// Hard placement constraint: a declared estimate excludes nodes reporting
/// less available memory. A node without a reading is not constrained.
pub fn memory_fits(node: &NodeView, estimate_bytes: Option<u64>) -> bool {
    let Some(estimate) = estimate_bytes else {
        return true;
    };
    node.snapshot
        .as_ref()
        .and_then(|s| s.memory_available_bytes)
        .is_none_or(|available| available >= estimate)
}

pub fn eligible(
    node: &NodeView,
    kind: ExecutionKind,
    now: i64,
    estimate_bytes: Option<u64>,
) -> bool {
    accepting(node, kind, now)
        && memory_fits(node, estimate_bytes)
        && node
            .snapshot
            .as_ref()
            .is_some_and(|s| s.active_runs.saturating_add(node.reserved_loops) < s.max_runs)
}

/// A ready node may durably accept work even when all execution slots are occupied.
pub fn accepting(node: &NodeView, kind: ExecutionKind, now: i64) -> bool {
    node.online
        && now.saturating_sub(node.last_seen_at) < STALE_MS
        && node.registration.kinds.contains(&kind)
        && node.snapshot.as_ref().is_some_and(|s| s.ready)
        && load(node).is_some()
}

pub fn select_queue_node<'a>(
    nodes: &'a [NodeView],
    kind: ExecutionKind,
    pinned: Option<&str>,
    now: i64,
    estimate_bytes: Option<u64>,
) -> Option<&'a NodeView> {
    select_node(nodes, kind, pinned, now, estimate_bytes).or_else(|| {
        nodes
            .iter()
            .filter(|n| {
                pinned.is_none_or(|id| n.registration.id == id)
                    && memory_fits(n, estimate_bytes)
                    && accepting(n, kind, now)
            })
            .min_by_key(|n| {
                (
                    n.snapshot
                        .as_ref()
                        .map(|s| s.pending_runs)
                        .unwrap_or(0)
                        .saturating_add(n.reserved_loops),
                    &n.registration.id,
                )
            })
    })
}

/// Lowest weighted load wins; equal load prefers the larger CPU capacity, then
/// the node ID. A pinned node that fails the memory constraint yields `None`:
/// pinned work is never re-dispatched to another node.
pub fn select_node<'a>(
    nodes: &'a [NodeView],
    kind: ExecutionKind,
    pinned: Option<&str>,
    now: i64,
    estimate_bytes: Option<u64>,
) -> Option<&'a NodeView> {
    nodes
        .iter()
        .filter(|n| {
            pinned.is_none_or(|id| n.registration.id == id)
                && eligible(n, kind, now, estimate_bytes)
        })
        .min_by(|a, b| {
            score(a)
                .unwrap()
                .total_cmp(&score(b).unwrap())
                .then_with(|| {
                    b.snapshot
                        .as_ref()
                        .unwrap()
                        .cpu_capacity
                        .total_cmp(&a.snapshot.as_ref().unwrap().cpu_capacity)
                })
                .then_with(|| a.registration.id.cmp(&b.registration.id))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::{NodeRegistration, NodeSnapshot, PROTOCOL_VERSION};
    /// `memory` is `(capacity, available)` in bytes; `None` = unreported.
    fn node(id: &str, cpu: f64, loops: u64, memory: Option<(u64, u64)>) -> NodeView {
        NodeView {
            registration: NodeRegistration {
                protocol_version: PROTOCOL_VERSION,
                id: id.into(),
                name: id.into(),
                version: "test".into(),
                maintenance_agent_id: format!("maint-{id}"),
                kinds: vec![ExecutionKind::Agent],
            },
            online: true,
            last_seen_at: 100,
            reserved_loops: 0,
            snapshot: Some(NodeSnapshot {
                pending_runs: 0,
                queue_order: Default::default(),
                generation: "g".into(),
                sequence: 1,
                cpu_capacity: cpu,
                memory_capacity_bytes: memory.map(|(capacity, _)| capacity),
                memory_available_bytes: memory.map(|(_, available)| available),
                active_agent_loops: loops,
                active_runs: 0,
                max_runs: 10,
                ready: true,
                resource_error: None,
                operators: Vec::new(),
            }),
        }
    }
    fn selected(nodes: &[NodeView], estimate: Option<u64>) -> String {
        select_node(nodes, ExecutionKind::Agent, None, 100, estimate)
            .unwrap()
            .registration
            .id
            .clone()
    }
    #[test]
    fn cpu_weight_reservations_pinning_and_offline() {
        let mut nodes = vec![
            node("a", 2.0, 2, None),
            node("b", 8.0, 4, None),
            node("c", 4.0, 3, None),
        ];
        assert_eq!(
            select_node(&nodes, ExecutionKind::Agent, None, 100, None)
                .unwrap()
                .registration
                .id,
            "b"
        );
        nodes[1].reserved_loops = 4;
        assert_eq!(
            select_node(&nodes, ExecutionKind::Agent, None, 100, None)
                .unwrap()
                .registration
                .id,
            "c"
        );
        assert_eq!(
            select_node(&nodes, ExecutionKind::Agent, Some("a"), 100, None)
                .unwrap()
                .registration
                .id,
            "a"
        );
        nodes[0].online = false;
        assert!(select_node(&nodes, ExecutionKind::Agent, Some("a"), 100, None).is_none());
        assert!(select_node(&nodes, ExecutionKind::Agent, None, 30_000, None).is_none());
    }
    #[test]
    fn full_nodes_queue_by_pending_count_without_bypassing_readiness_or_pinning() {
        let mut nodes = vec![node("a", 2.0, 10, None), node("b", 8.0, 10, None)];
        for n in &mut nodes {
            n.snapshot.as_mut().unwrap().active_runs = 10;
        }
        nodes[0].snapshot.as_mut().unwrap().pending_runs = 2;
        assert_eq!(
            select_queue_node(&nodes, ExecutionKind::Agent, None, 100, None)
                .unwrap()
                .registration
                .id,
            "b"
        );
        assert_eq!(
            select_queue_node(&nodes, ExecutionKind::Agent, Some("a"), 100, None)
                .unwrap()
                .registration
                .id,
            "a"
        );
        nodes[0].snapshot.as_mut().unwrap().active_runs = 9;
        assert_eq!(
            select_queue_node(&nodes, ExecutionKind::Agent, None, 100, None)
                .unwrap()
                .registration
                .id,
            "a",
            "available slots take priority over pending count"
        );
        nodes[0].snapshot.as_mut().unwrap().ready = false;
        assert!(select_queue_node(&nodes, ExecutionKind::Agent, Some("a"), 100, None).is_none());
        assert!(select_queue_node(&nodes, ExecutionKind::Agent, None, 30_000, None).is_none());
    }

    #[test]
    fn invalid_cpu_and_duplicate_team_members_are_rejected() {
        assert!(load(&node("n", 0.0, 0, None)).is_none());
        assert!(load(&node("n", f64::NAN, 0, None)).is_none());
        assert!(!crate::fleet::valid_id("../x"));
        let mut team = crate::fleet::TeamDefinition {
            name: "t".into(),
            captain: "a".into(),
            members: vec![],
            memory_estimate_bytes: None,
        };
        assert!(team.validate().is_err());
    }

    #[test]
    fn memory_load_requires_both_fields_and_a_positive_capacity() {
        let gib = 1 << 30;
        assert_eq!(
            memory_load(&node("n", 4.0, 0, Some((gib, gib / 4)))),
            Some(0.75)
        );
        // Availability above capacity (usage lag) clamps to zero load, never negative.
        assert_eq!(
            memory_load(&node("n", 4.0, 0, Some((gib, 2 * gib)))),
            Some(0.0)
        );
        assert_eq!(memory_load(&node("n", 4.0, 0, Some((0, 0)))), None);
        let mut partial = node("n", 4.0, 0, Some((gib, 0)));
        partial.snapshot.as_mut().unwrap().memory_available_bytes = None;
        assert_eq!(memory_load(&partial), None);
        assert_eq!(memory_load(&node("n", 4.0, 0, None)), None);
        assert!(partial
            .snapshot
            .as_ref()
            .unwrap()
            .memory_capacity_bytes
            .is_some());
    }

    #[test]
    fn lower_memory_pressure_wins_at_equal_cpu_load() {
        // Same CPU load (0.25): only the reported memory differs.
        let nodes = vec![
            node("a", 4.0, 1, Some((100, 50))),
            node("b", 4.0, 1, Some((100, 25))),
            node("c", 4.0, 1, Some((100, 100))),
        ];
        assert_eq!(selected(&nodes, None), "c");
        assert_eq!(
            selected(&nodes[..2], None),
            "a",
            "75% used loses to 50% used"
        );
        // Memory outweighs the CPU-capacity tie-break: equal CPU load, but b
        // keeps more memory free although a has the larger capacity.
        let nodes = vec![
            node("a", 8.0, 2, Some((100, 10))),
            node("b", 4.0, 1, Some((100, 90))),
        ];
        assert_eq!(selected(&nodes, None), "b");
        assert_eq!(
            score(&node("a", 4.0, 1, Some((100, 50)))),
            Some(CPU_WEIGHT * 0.25 + MEMORY_WEIGHT * 0.5)
        );
    }

    #[test]
    fn unknown_memory_is_compared_on_cpu_alone_not_as_zero_pressure() {
        // CPU load 0.5 on every node; only the memory reports differ.
        let unknown = node("u", 4.0, 2, None);
        assert_eq!(score(&unknown), Some(0.5));
        assert_eq!(
            score(&node("r", 8.0, 4, Some((100, 100)))),
            Some(CPU_WEIGHT * 0.5),
            "zero memory pressure is reported, not assumed"
        );
        // A reported node whose memory load equals its CPU load ties with the
        // unknown node; CPU capacity breaks the tie either way.
        let nodes = vec![unknown.clone(), node("r", 8.0, 4, Some((100, 50)))];
        assert_eq!(
            score(&nodes[1]),
            Some(CPU_WEIGHT * 0.5 + MEMORY_WEIGHT * 0.5)
        );
        assert_eq!(selected(&nodes, None), "r");
        let nodes = vec![unknown.clone(), node("r", 2.0, 1, Some((100, 50)))];
        assert_eq!(
            selected(&nodes, None),
            "u",
            "larger CPU capacity wins the tie"
        );
        // Mild memory pressure (10%) still beats the unknown node: unknown is
        // not treated as 0% memory pressure (that would score 0.35 < 0.38).
        let nodes = vec![unknown.clone(), node("r", 8.0, 4, Some((100, 90)))];
        assert_eq!(selected(&nodes, None), "r");
        // Heavy memory pressure (75%) loses to the unknown node: unknown is
        // not penalized either (as 100% pressure it would score 0.65 > 0.575).
        let nodes = vec![unknown, node("r", 8.0, 4, Some((100, 25)))];
        assert_eq!(selected(&nodes, None), "u");
    }

    #[test]
    fn memory_estimate_is_a_hard_constraint() {
        let gib = 1 << 30;
        let mut nodes = vec![
            node("a", 4.0, 0, Some((8 * gib, gib))),
            node("b", 4.0, 0, None),
            node("c", 4.0, 1, Some((8 * gib, 4 * gib))),
        ];
        // Without an estimate every node qualifies; the CPU-idle unknown-memory
        // node scores 0 on CPU alone, below a's 7/8 memory pressure.
        assert_eq!(selected(&nodes, None), "b");
        // a cannot host 2 GiB, b has no reading (not constrained), c fits.
        assert_eq!(selected(&nodes, Some(2 * gib)), "b");
        nodes[1].online = false;
        assert_eq!(selected(&nodes, Some(2 * gib)), "c");
        // Equal CPU load is not required: a's 7/8 memory pressure (0.2625)
        // still beats c's CPU load 0.25 plus 1/2 memory pressure (0.325).
        assert_eq!(
            selected(&nodes, Some(gib)),
            "a",
            "available == estimate fits"
        );
        assert!(
            memory_fits(&nodes[1], Some(2 * gib)),
            "unreported node is not constrained"
        );
        assert!(memory_fits(&nodes[0], None) && memory_fits(&nodes[0], Some(0)));
        assert!(!memory_fits(&nodes[0], Some(gib + 1)));
        assert!(!eligible(
            &nodes[0],
            ExecutionKind::Agent,
            100,
            Some(2 * gib)
        ));
        assert!(eligible(&nodes[0], ExecutionKind::Agent, 100, Some(gib)));
        // Pinned work that does not fit is never re-dispatched.
        assert!(select_node(&nodes, ExecutionKind::Agent, Some("a"), 100, Some(2 * gib)).is_none());
        assert!(
            select_queue_node(&nodes, ExecutionKind::Agent, Some("a"), 100, Some(2 * gib))
                .is_none()
        );
    }

    #[test]
    fn queue_fallback_excludes_insufficient_memory() {
        let gib = 1 << 30;
        let mut nodes = vec![
            node("a", 4.0, 10, Some((8 * gib, gib))),
            node("b", 8.0, 10, Some((8 * gib, 4 * gib))),
        ];
        for n in &mut nodes {
            n.snapshot.as_mut().unwrap().active_runs = 10;
        }
        nodes[0].snapshot.as_mut().unwrap().pending_runs = 0;
        nodes[1].snapshot.as_mut().unwrap().pending_runs = 2;
        // All slots are taken: the pending-count fallback still applies the
        // memory constraint before comparing queue depth.
        let queue = |estimate: Option<u64>| {
            select_queue_node(&nodes, ExecutionKind::Agent, None, 100, estimate)
                .unwrap()
                .registration
                .id
                .clone()
        };
        assert_eq!(queue(None), "a", "no estimate: shallower queue wins");
        assert_eq!(queue(Some(2 * gib)), "b", "a is excluded by memory");
        assert!(
            select_queue_node(&nodes, ExecutionKind::Agent, Some("a"), 100, Some(2 * gib))
                .is_none()
        );
        nodes[1].online = false;
        assert!(
            select_queue_node(&nodes, ExecutionKind::Agent, None, 100, Some(2 * gib)).is_none()
        );
    }
}

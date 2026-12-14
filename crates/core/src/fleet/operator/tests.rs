use super::*;
use crate::fleet::{Assignment, CreateExecution, ExecutionIndex, ExecutionKind, ExecutionStatus};
use serde_json::json;

fn sample_isolated() -> OperatorSpec {
    OperatorSpec {
        id: "op-01M9TEST000000000000000000".into(),
        node_id: "node-01M1V4D6HHP3F0WRNSR105KZXV".into(),
        name: "alice".into(),
        role: OperatorRole::Isolated,
        linux_username: "op-alice".into(),
        uid: Some(1050),
        gid: Some(1050),
        home_dir: "/home/op-alice".into(),
        path_grants: vec![
            PathGrant {
                path: "/srv/shared-repo".into(),
                mode: PathGrantMode::Ro,
            },
            PathGrant {
                path: "/data/alice-scratch".into(),
                mode: PathGrantMode::Rw,
            },
        ],
        egress_policy: EgressPolicy::Enforced {
            l4: L4EgressRule {
                cidrs: vec!["10.20.0.0/16".into(), "2001:db8::/32".into()],
                ports: vec![
                    PortRange::single(443),
                    PortRange {
                        start: 8000,
                        end: 8080,
                    },
                ],
                proto: L4Proto::Tcp,
                allow_dns: true,
                block_private_ssrf: true,
                block_quic: true,
            },
            l7: vec![L7HttpRule {
                hosts: vec!["api.github.com".into(), "*.openai.com".into()],
                methods: vec!["GET".into(), "POST".into()],
                path_prefixes: vec!["/v1/".into(), "/repos/".into()],
                protocols: vec![L7Proto::Http1, L7Proto::Http2, L7Proto::Grpc],
                tls_mode: TlsInspectMode::MitmL7,
            }],
        },
        enabled: true,
        health_error: None,
        created_at: 1000,
        updated_at: 2000,
    }
}

#[test]
fn builtin_root_spec_validates_and_summarizes() {
    let spec = OperatorSpec::builtin_root("node-04", 12345);
    assert_eq!(spec.id, "op-root-node-04");
    assert_eq!(spec.role, OperatorRole::Root);
    assert_eq!(spec.uid, Some(0));
    assert_eq!(spec.home_dir, "/root");
    assert!(spec.validate().is_ok());

    let summary = spec.summary();
    assert_eq!(summary.egress_mode, EgressMode::Full);
    assert_eq!(summary.path_grant_count, 0);
}

#[test]
fn isolated_operator_serde_round_trip_and_summary() {
    let spec = sample_isolated();
    assert!(spec.validate().is_ok());

    let serialized = serde_json::to_value(&spec).unwrap();
    let decoded: OperatorSpec = serde_json::from_value(serialized).unwrap();
    assert_eq!(decoded, spec);

    let summary = decoded.summary();
    assert_eq!(summary.egress_mode, EgressMode::Enforced);
    assert_eq!(summary.path_grant_count, 2);
}

#[test]
fn rejects_reserved_linux_users_root_uid_and_bad_names() {
    let mut bad = sample_isolated();
    bad.linux_username = "root".into();
    assert!(bad.validate().is_err());

    bad.linux_username = "sshd".into();
    assert!(bad.validate().is_err());

    bad.linux_username = "op-alice".into();
    bad.uid = Some(0);
    assert!(bad.validate().is_err());

    bad.uid = Some(1050);
    bad.name = "root".into();
    assert!(bad.validate().is_err());

    bad.name = "Alice".into();
    assert!(bad.validate().is_err());
}

#[test]
fn rejects_path_traversal_and_sensitive_system_paths() {
    let mut bad = sample_isolated();
    bad.home_dir = "/home/../root".into();
    assert!(bad.validate().is_err());

    bad.home_dir = "/etc/op-alice".into();
    assert!(bad.validate().is_err());

    bad.home_dir = "/home/op-alice".into();
    for forbidden in [
        "/",
        "/etc",
        "/etc/shadow",
        "/root",
        "/root/.ssh",
        "/proc/1",
        "/sys",
    ] {
        bad.path_grants = vec![PathGrant {
            path: forbidden.into(),
            mode: PathGrantMode::Ro,
        }];
        assert!(
            bad.validate().is_err(),
            "expected {forbidden} to be rejected"
        );
    }
}

#[test]
fn validates_ebpf_l4_and_l7_egress_policies() {
    let mut root = OperatorSpec::builtin_root("node-04", 1);
    root.egress_policy = EgressPolicy::DenyAll;
    assert!(root.validate().is_err());

    let mut op = sample_isolated();
    op.egress_policy = EgressPolicy::DenyAll;
    assert!(op.validate().is_ok());

    // Bad IPv4 / IPv6 CIDRs
    assert!(validate_cidr("10.0.0.1").is_err());
    assert!(validate_cidr("10.0.0.1/33").is_err());
    assert!(validate_cidr("2001:db8::/129").is_err());
    assert!(validate_cidr("not-an-ip/24").is_err());
    assert!(validate_cidr("0.0.0.0/0").is_ok());
    assert!(validate_cidr("::/0").is_ok());

    // Bad port range
    op.egress_policy = EgressPolicy::Enforced {
        l4: L4EgressRule {
            ports: vec![PortRange {
                start: 443,
                end: 80,
            }],
            ..Default::default()
        },
        l7: vec![],
    };
    assert!(op.validate().is_err());

    // Bad L7 host, method, path prefix, empty protocols
    op.egress_policy = EgressPolicy::Enforced {
        l4: L4EgressRule::default(),
        l7: vec![L7HttpRule {
            hosts: vec!["https://example.com".into()],
            methods: vec![],
            path_prefixes: vec![],
            protocols: vec![L7Proto::Http2],
            tls_mode: TlsInspectMode::SniOnly,
        }],
    };
    assert!(op.validate().is_err());

    op.egress_policy = EgressPolicy::Enforced {
        l4: L4EgressRule::default(),
        l7: vec![L7HttpRule {
            hosts: vec!["api.example.com".into()],
            methods: vec!["get".into()],
            path_prefixes: vec![],
            protocols: vec![L7Proto::Http1],
            tls_mode: TlsInspectMode::SniOnly,
        }],
    };
    assert!(op.validate().is_err());

    op.egress_policy = EgressPolicy::Enforced {
        l4: L4EgressRule::default(),
        l7: vec![L7HttpRule {
            hosts: vec!["api.example.com".into()],
            methods: vec!["GET".into()],
            path_prefixes: vec!["relative/path".into()],
            protocols: vec![L7Proto::Http1],
            tls_mode: TlsInspectMode::SniOnly,
        }],
    };
    assert!(op.validate().is_err());
}

#[test]
fn create_execution_and_assignment_carry_operator_identity_backward_compatibly() {
    let legacy: CreateExecution = serde_json::from_value(json!({
        "id": "operator-1",
        "kind": "operator",
        "input": {"prompt": "hi"}
    }))
    .unwrap();
    assert_eq!(legacy.operator_id(), None);
    assert!(legacy.validate().is_ok());

    let with_op = CreateExecution {
        id: "operator-2".into(),
        kind: ExecutionKind::Operator,
        target: Some("act".into()),
        input: json!({"prompt": "hi", "operator_id": "op-root-node-04"}),
        node_id: Some("node-04".into()),
    };
    assert_eq!(with_op.operator_id(), Some("op-root-node-04"));
    assert!(with_op.validate().is_ok());

    let bad_op = CreateExecution {
        id: "operator-3".into(),
        kind: ExecutionKind::Operator,
        target: None,
        input: json!({"prompt": "hi", "operator_id": "../bad id"}),
        node_id: None,
    };
    assert!(bad_op.validate().is_err());

    let mut assignment = Assignment {
        private_context: None,
        runtime: None,
        codex: None,
        index: ExecutionIndex {
            id: "operator-2".into(),
            created_at: 1,
            kind: ExecutionKind::Operator,
            node_id: "node-04".into(),
            status: ExecutionStatus::Pending,
        },
        request: with_op,
        definition: None,
    };
    assert_eq!(assignment.operator_spec().unwrap(), None);
    let spec = sample_isolated();
    assignment.set_operator_spec(&spec).unwrap();
    assert_eq!(assignment.operator_spec().unwrap(), Some(spec));
}

#[test]
fn node_snapshot_operators_round_trip_and_default_when_absent() {
    use crate::fleet::{NodeSnapshot, QueueOrder};
    let root = OperatorSpec::builtin_root("node04", 1).summary();
    let snap = NodeSnapshot {
        pending_runs: 0,
        queue_order: QueueOrder::Fifo,
        generation: "g-1".into(),
        sequence: 1,
        cpu_capacity: 4.0,
        memory_capacity_bytes: None,
        memory_available_bytes: None,
        active_agent_loops: 0,
        active_runs: 0,
        max_runs: 4,
        ready: true,
        resource_error: None,
        operators: vec![root.clone()],
    };
    let wire = serde_json::to_value(&snap).unwrap();
    assert_eq!(wire["operators"][0]["role"], "root");
    assert_eq!(wire["operators"][0]["linux_username"], "root");
    assert_eq!(wire["operators"][0]["uid"], 0);
    assert_eq!(wire["operators"][0]["egress_mode"], "full");
    let decoded: NodeSnapshot = serde_json::from_value(wire).unwrap();
    assert_eq!(decoded.operators, vec![root]);

    let legacy_wire = serde_json::json!({
        "generation": "g-legacy",
        "sequence": 2,
        "cpu_capacity": 2.0,
        "active_agent_loops": 0,
        "active_runs": 0,
        "max_runs": 2,
        "ready": true
    });
    let legacy: NodeSnapshot = serde_json::from_value(legacy_wire).unwrap();
    assert!(legacy.operators.is_empty());
}

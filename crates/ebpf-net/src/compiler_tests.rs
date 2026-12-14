use crate::abi::{
    decode_audit_event, L4RuleVal, LpmV4Data, LpmV6Data, OrigDstVal, PolicyVal, RawAuditEvent,
    AUDIT_ACTION_DENY, AUDIT_REASON_BLOCK_SSRF, FLAG_ALLOW_DNS, FLAG_ALLOW_LOOPBACK,
    FLAG_BLOCK_PRIVATE_SSRF, FLAG_BLOCK_QUIC, FLAG_L7_ENABLED, IPPROTO_TCP, L4_PROTO_TCP,
    L4_PROTO_UDP, L4_RULE_ACTION_ALLOW, L4_RULE_ACTION_DENY_SSRF, MAX_L4_PORT_RANGES,
    POLICY_MODE_DENY_ALL, POLICY_MODE_ENFORCED, POLICY_MODE_FULL,
};
use crate::compiler::{
    compile_operator_policy, CompileOptions, SSRF_DENY_CIDRS_V4, SSRF_DENY_CIDRS_V6,
};
use opencoder_core::fleet::{
    EgressPolicy, L4EgressRule, L4Proto, L7HttpRule, L7Proto, PortRange, TlsInspectMode,
};
use std::mem::size_of;

#[test]
fn abi_struct_sizes_match_kernel_c_layout() {
    assert_eq!(size_of::<PolicyVal>(), 16);
    assert_eq!(size_of::<LpmV4Data>(), 8);
    assert_eq!(size_of::<LpmV6Data>(), 20);
    assert_eq!(size_of::<L4RuleVal>(), 4 + MAX_L4_PORT_RANGES * 4);
    assert_eq!(size_of::<OrigDstVal>(), 56);
    assert_eq!(size_of::<RawAuditEvent>(), 56);
}

#[test]
fn root_uid_rejects_non_full_policies() {
    let err =
        compile_operator_policy(0, &EgressPolicy::DenyAll, &CompileOptions::default()).unwrap_err();
    assert!(err.contains("uid 0"));

    let ok = compile_operator_policy(0, &EgressPolicy::Full, &CompileOptions::default()).unwrap();
    assert_eq!(ok.policy.mode, POLICY_MODE_FULL);
    assert!(ok.v4_rules.is_empty());
    assert!(ok.v6_rules.is_empty());
}

#[test]
fn deny_all_compiles_with_loopback_toggle() {
    let with_lo = compile_operator_policy(
        1501,
        &EgressPolicy::DenyAll,
        &CompileOptions {
            allow_loopback_in_deny_all: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(with_lo.policy.mode, POLICY_MODE_DENY_ALL);
    assert_ne!(with_lo.policy.flags & FLAG_ALLOW_LOOPBACK, 0);

    let without_lo = compile_operator_policy(
        1501,
        &EgressPolicy::DenyAll,
        &CompileOptions {
            allow_loopback_in_deny_all: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(without_lo.policy.flags & FLAG_ALLOW_LOOPBACK, 0);
}

#[test]
fn enforced_ssrf_blocks_metadata_while_more_specific_cidr_overrides_cleanly() {
    let policy = EgressPolicy::Enforced {
        l4: L4EgressRule {
            cidrs: vec![
                "0.0.0.0/0".into(),
                "10.20.30.99/24".into(),
                "2001:db8::/32".into(),
            ],
            ports: vec![
                PortRange::single(443),
                PortRange {
                    start: 8000,
                    end: 8080,
                },
            ],
            proto: L4Proto::Both,
            allow_dns: true,
            block_private_ssrf: true,
            block_quic: true,
        },
        l7: vec![],
    };

    let compiled = compile_operator_policy(1502, &policy, &CompileOptions::default()).unwrap();
    assert_eq!(compiled.policy.mode, POLICY_MODE_ENFORCED);
    assert_ne!(compiled.policy.flags & FLAG_ALLOW_DNS, 0);
    assert_ne!(compiled.policy.flags & FLAG_BLOCK_PRIVATE_SSRF, 0);
    assert_ne!(compiled.policy.flags & FLAG_BLOCK_QUIC, 0);
    assert_eq!(compiled.policy.flags & FLAG_L7_ENABLED, 0);

    // Every SSRF CIDR is emitted plus the 2 explicit IPv4 rules (0.0.0.0/0 + 10.20.30.0/24).
    assert_eq!(compiled.v4_rules.len(), SSRF_DENY_CIDRS_V4.len() + 2);
    assert_eq!(compiled.v6_rules.len(), SSRF_DENY_CIDRS_V6.len() + 1);

    // 169.254.0.0/16 must remain DENY_SSRF (prefix_len = 32 + 16 = 48).
    let metadata = compiled
        .v4_rules
        .iter()
        .find(|(k, _)| k.addr == [169, 254, 0, 0] && k.prefix_len == 48)
        .expect("169.254.0.0/16 deny rule present");
    assert_eq!(metadata.1.action, L4_RULE_ACTION_DENY_SSRF);

    // Host bits in 10.20.30.99/24 must be masked to 10.20.30.0/24 (prefix_len = 56).
    let explicit_private = compiled
        .v4_rules
        .iter()
        .find(|(k, _)| k.addr == [10, 20, 30, 0] && k.prefix_len == 56)
        .expect("explicit 10.20.30.0/24 allow rule present");
    assert_eq!(explicit_private.1.action, L4_RULE_ACTION_ALLOW);
    assert_eq!(explicit_private.1.proto_mask, L4_PROTO_TCP | L4_PROTO_UDP);
    assert_eq!(explicit_private.1.allow_all_ports, 0);
    assert_eq!(explicit_private.1.range_count, 2);
    assert_eq!(explicit_private.1.ranges[0].start, 443);
    assert_eq!(explicit_private.1.ranges[1].start, 8000);
    assert_eq!(explicit_private.1.ranges[1].end, 8080);
}

#[test]
fn enforced_l7_enables_redirect_port_when_configured() {
    let policy = EgressPolicy::Enforced {
        l4: L4EgressRule::default(),
        l7: vec![L7HttpRule {
            hosts: vec!["api.example.com".into()],
            methods: vec!["GET".into()],
            path_prefixes: vec!["/v1".into()],
            protocols: vec![L7Proto::Http1, L7Proto::Http2],
            tls_mode: TlsInspectMode::SniOnly,
        }],
    };
    let opts = CompileOptions {
        l7_redirect_port: 15080,
        l7_redirect_port6: 15081,
        ..Default::default()
    };
    let compiled = compile_operator_policy(1503, &policy, &opts).unwrap();
    assert_ne!(compiled.policy.flags & FLAG_L7_ENABLED, 0);
    assert_eq!(compiled.policy.l7_redirect_port, 15080);
    assert_eq!(compiled.policy.l7_redirect_port6, 15081);
}

#[test]
fn rejects_excessive_port_ranges_and_decodes_audit_event() {
    let too_many: Vec<PortRange> = (1..=33).map(PortRange::single).collect();
    let policy = EgressPolicy::Enforced {
        l4: L4EgressRule {
            cidrs: vec!["1.1.1.1/32".into()],
            ports: too_many,
            proto: L4Proto::Tcp,
            allow_dns: true,
            block_private_ssrf: false,
            block_quic: true,
        },
        l7: vec![],
    };
    assert!(compile_operator_policy(1504, &policy, &CompileOptions::default()).is_err());

    let mut raw = RawAuditEvent {
        ts_ns: 12345,
        uid: 1504,
        pid: 4321,
        family: 4,
        proto: IPPROTO_TCP,
        action: AUDIT_ACTION_DENY,
        reason: AUDIT_REASON_BLOCK_SSRF,
        dst_port: 80,
        _pad: 0,
        dst_ip: [u32::from_ne_bytes([169, 254, 169, 254]), 0, 0, 0],
        comm: [0; 16],
    };
    raw.comm[..4].copy_from_slice(b"curl");
    let decoded = decode_audit_event(&raw, "op-alice".into(), 1700000000000);
    assert_eq!(decoded.operator_id, "op-alice");
    assert_eq!(decoded.comm, "curl");
    assert_eq!(decoded.dst, "169.254.169.254:80");
    assert_eq!(decoded.proto, "tcp");
    assert_eq!(decoded.decision, "deny");
    assert_eq!(decoded.reason.as_deref(), Some("block_private_ssrf"));
}

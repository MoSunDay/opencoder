//! Pure functional compiler turning declarative [`EgressPolicy`] rules into
//! deterministic eBPF Map entries (`OP_POLICY_MAP`, `OP_L4_ALLOW_V4`, `OP_L4_ALLOW_V6`).

use crate::abi::{
    L4PortRange, L4RuleVal, LpmV4Data, LpmV6Data, PolicyVal, FLAG_ALLOW_DNS, FLAG_ALLOW_LOOPBACK,
    FLAG_AUDIT_ALLOW, FLAG_BLOCK_PRIVATE_SSRF, FLAG_BLOCK_QUIC, FLAG_L7_ENABLED, L4_PROTO_TCP,
    L4_PROTO_UDP, L4_RULE_ACTION_ALLOW, L4_RULE_ACTION_DENY_SSRF, MAX_L4_PORT_RANGES,
    POLICY_MODE_DENY_ALL, POLICY_MODE_ENFORCED, POLICY_MODE_FULL,
};
use ipnet::IpNet;
use opencoder_core::fleet::{EgressPolicy, L4EgressRule, L4Proto};
use std::collections::BTreeMap;
use std::str::FromStr;

/// Standard private, loopback, link-local, cloud-metadata, and reserved IPv4 CIDRs
/// blocked by default when `block_private_ssrf == true`.
pub const SSRF_DENY_CIDRS_V4: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "224.0.0.0/4",
    "240.0.0.0/4",
];

/// Standard private, loopback, link-local, and multicast IPv6 CIDRs blocked by default
/// when `block_private_ssrf == true`.
pub const SSRF_DENY_CIDRS_V6: &[&str] = &[
    "::/128",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
    "ff00::/8",
];

/// Default TCP destination ports transparently redirected when L7 rules are active.
pub const DEFAULT_L7_PORTS: &[u16] = &[80, 443, 8080, 8443];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompileOptions {
    pub allow_loopback_in_deny_all: bool,
    pub l7_redirect_port: u16,
    pub l7_redirect_port6: u16,
    pub audit_allow: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            allow_loopback_in_deny_all: true,
            l7_redirect_port: 0,
            l7_redirect_port6: 0,
            audit_allow: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CompiledLpmV4Key {
    pub prefix_len: u32,
    pub uid_be: u32,
    pub addr: [u8; 4],
}

impl CompiledLpmV4Key {
    pub fn to_data(self) -> LpmV4Data {
        LpmV4Data {
            uid_be: self.uid_be,
            addr: self.addr,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CompiledLpmV6Key {
    pub prefix_len: u32,
    pub uid_be: u32,
    pub addr: [u8; 16],
}

impl CompiledLpmV6Key {
    pub fn to_data(self) -> LpmV6Data {
        LpmV6Data {
            uid_be: self.uid_be,
            addr: self.addr,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledUidPolicy {
    pub uid: u32,
    pub policy: PolicyVal,
    pub v4_rules: Vec<(CompiledLpmV4Key, L4RuleVal)>,
    pub v6_rules: Vec<(CompiledLpmV6Key, L4RuleVal)>,
}

fn proto_mask(proto: L4Proto) -> u8 {
    match proto {
        L4Proto::Tcp => L4_PROTO_TCP,
        L4Proto::Udp => L4_PROTO_UDP,
        L4Proto::Both => L4_PROTO_TCP | L4_PROTO_UDP,
    }
}

fn compile_allow_rule_val(l4: &L4EgressRule) -> Result<L4RuleVal, String> {
    if l4.ports.len() > MAX_L4_PORT_RANGES {
        return Err(format!(
            "l4.ports contains {} ranges, exceeding eBPF maximum {MAX_L4_PORT_RANGES}",
            l4.ports.len()
        ));
    }
    let mut val = L4RuleVal {
        action: L4_RULE_ACTION_ALLOW,
        proto_mask: proto_mask(l4.proto),
        allow_all_ports: u8::from(l4.ports.is_empty()),
        range_count: l4.ports.len() as u8,
        ranges: [L4PortRange::default(); MAX_L4_PORT_RANGES],
    };
    for (idx, range) in l4.ports.iter().enumerate() {
        if range.start == 0 || range.start > range.end {
            return Err(format!(
                "invalid port range {}-{} (must be 1..=65535 with start <= end)",
                range.start, range.end
            ));
        }
        val.ranges[idx] = L4PortRange {
            start: range.start,
            end: range.end,
        };
    }
    Ok(val)
}

fn ssrf_deny_rule_val() -> L4RuleVal {
    L4RuleVal {
        action: L4_RULE_ACTION_DENY_SSRF,
        proto_mask: L4_PROTO_TCP | L4_PROTO_UDP,
        allow_all_ports: 1,
        range_count: 0,
        ranges: [L4PortRange::default(); MAX_L4_PORT_RANGES],
    }
}

fn insert_cidr(
    uid_be: u32,
    cidr: &str,
    val: L4RuleVal,
    v4_map: &mut BTreeMap<CompiledLpmV4Key, L4RuleVal>,
    v6_map: &mut BTreeMap<CompiledLpmV6Key, L4RuleVal>,
) -> Result<(), String> {
    let net = IpNet::from_str(cidr).map_err(|e| format!("invalid CIDR '{cidr}': {e}"))?;
    match net {
        IpNet::V4(v4) => {
            let key = CompiledLpmV4Key {
                prefix_len: 32 + u32::from(v4.prefix_len()),
                uid_be,
                addr: v4.network().octets(),
            };
            v4_map.insert(key, val);
        }
        IpNet::V6(v6) => {
            let key = CompiledLpmV6Key {
                prefix_len: 32 + u32::from(v6.prefix_len()),
                uid_be,
                addr: v6.network().octets(),
            };
            v6_map.insert(key, val);
        }
    }
    Ok(())
}

/// Pure compiler translating an Operator's UID and declarative [`EgressPolicy`]
/// into BPF map payloads. Refuses any non-`Full` policy on `uid == 0`.
pub fn compile_operator_policy(
    uid: u32,
    policy: &EgressPolicy,
    opts: &CompileOptions,
) -> Result<CompiledUidPolicy, String> {
    if uid == 0 && !matches!(policy, EgressPolicy::Full) {
        return Err("uid 0 (built-in root operator) is always exempt and must use Full".into());
    }

    let audit_flag = if opts.audit_allow {
        FLAG_AUDIT_ALLOW
    } else {
        0
    };

    match policy {
        EgressPolicy::Full => Ok(CompiledUidPolicy {
            uid,
            policy: PolicyVal {
                mode: POLICY_MODE_FULL,
                flags: audit_flag,
                l7_redirect_port: 0,
                l7_redirect_port6: 0,
                _reserved: 0,
            },
            v4_rules: Vec::new(),
            v6_rules: Vec::new(),
        }),
        EgressPolicy::DenyAll => {
            let mut flags = audit_flag;
            if opts.allow_loopback_in_deny_all {
                flags |= FLAG_ALLOW_LOOPBACK;
            }
            Ok(CompiledUidPolicy {
                uid,
                policy: PolicyVal {
                    mode: POLICY_MODE_DENY_ALL,
                    flags,
                    l7_redirect_port: 0,
                    l7_redirect_port6: 0,
                    _reserved: 0,
                },
                v4_rules: Vec::new(),
                v6_rules: Vec::new(),
            })
        }
        EgressPolicy::Enforced { l4, l7 } => {
            let mut flags = audit_flag;
            if l4.allow_dns {
                flags |= FLAG_ALLOW_DNS;
            }
            if l4.block_private_ssrf {
                flags |= FLAG_BLOCK_PRIVATE_SSRF;
            }
            if l4.block_quic {
                flags |= FLAG_BLOCK_QUIC;
            }
            let l7_active = !l7.is_empty() && (opts.l7_redirect_port > 0 || opts.l7_redirect_port6 > 0);
            if l7_active {
                flags |= FLAG_L7_ENABLED;
            }

            let uid_be = uid.to_be();
            let mut v4_map = BTreeMap::new();
            let mut v6_map = BTreeMap::new();

            if l4.block_private_ssrf {
                let deny_val = ssrf_deny_rule_val();
                for cidr in SSRF_DENY_CIDRS_V4 {
                    insert_cidr(uid_be, cidr, deny_val, &mut v4_map, &mut v6_map)?;
                }
                for cidr in SSRF_DENY_CIDRS_V6 {
                    insert_cidr(uid_be, cidr, deny_val, &mut v4_map, &mut v6_map)?;
                }
            }

            let allow_val = compile_allow_rule_val(l4)?;
            for cidr in &l4.cidrs {
                insert_cidr(uid_be, cidr, allow_val, &mut v4_map, &mut v6_map)?;
            }

            Ok(CompiledUidPolicy {
                uid,
                policy: PolicyVal {
                    mode: POLICY_MODE_ENFORCED,
                    flags,
                    l7_redirect_port: if l7_active { opts.l7_redirect_port } else { 0 },
                    l7_redirect_port6: if l7_active { opts.l7_redirect_port6 } else { 0 },
                    _reserved: 0,
                },
                v4_rules: v4_map.into_iter().collect(),
                v6_rules: v6_map.into_iter().collect(),
            })
        }
    }
}

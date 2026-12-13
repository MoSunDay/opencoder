//! Binary ABI shared byte-for-byte with `bpf/common.h` and `bpf/operator_egress.bpf.c`.

use opencoder_core::fleet::EbpfAuditEvent;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const POLICY_MODE_FULL: u32 = 0;
pub const POLICY_MODE_DENY_ALL: u32 = 1;
pub const POLICY_MODE_ENFORCED: u32 = 2;

pub const FLAG_ALLOW_DNS: u32 = 1 << 0;
pub const FLAG_BLOCK_PRIVATE_SSRF: u32 = 1 << 1;
pub const FLAG_BLOCK_QUIC: u32 = 1 << 2;
pub const FLAG_L7_ENABLED: u32 = 1 << 3;
pub const FLAG_ALLOW_LOOPBACK: u32 = 1 << 4;
pub const FLAG_AUDIT_ALLOW: u32 = 1 << 5;

pub const L4_RULE_ACTION_ALLOW: u8 = 1;
pub const L4_RULE_ACTION_DENY_SSRF: u8 = 2;

pub const L4_PROTO_TCP: u8 = 1 << 0;
pub const L4_PROTO_UDP: u8 = 1 << 1;

pub const MAX_L4_PORT_RANGES: usize = 32;

pub const AUDIT_ACTION_ALLOW: u8 = 1;
pub const AUDIT_ACTION_DENY: u8 = 2;
pub const AUDIT_ACTION_REDIRECT: u8 = 3;

pub const AUDIT_REASON_NONE: u8 = 0;
pub const AUDIT_REASON_DENY_ALL: u8 = 1;
pub const AUDIT_REASON_BLOCK_QUIC: u8 = 2;
pub const AUDIT_REASON_BLOCK_SSRF: u8 = 3;
pub const AUDIT_REASON_NO_L4_RULE: u8 = 4;
pub const AUDIT_REASON_PORT_NOT_ALLOWED: u8 = 5;
pub const AUDIT_REASON_PROTO_MISMATCH: u8 = 6;
pub const AUDIT_REASON_L4_ALLOW: u8 = 7;
pub const AUDIT_REASON_DNS_ALLOW: u8 = 8;
pub const AUDIT_REASON_L7_REDIRECT: u8 = 9;
pub const AUDIT_REASON_LOOPBACK_ALLOW: u8 = 10;
pub const AUDIT_REASON_UNSUPPORTED_PROTO: u8 = 11;

pub const IPPROTO_ICMP: u8 = 1;
pub const IPPROTO_TCP: u8 = 6;
pub const IPPROTO_UDP: u8 = 17;
pub const IPPROTO_ICMPV6: u8 = 58;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub struct PolicyVal {
    pub mode: u32,
    pub flags: u32,
    pub l7_redirect_port: u16,
    pub l7_redirect_port6: u16,
    pub _reserved: u32,
}

/// Data payload wrapped by `aya::maps::lpm_trie::Key<LpmV4Data>`.
/// Total LPM key size = 4 (prefixlen) + 8 = 12 bytes, matching `struct lpm_v4_key`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct LpmV4Data {
    pub uid_be: u32,
    pub addr: [u8; 4],
}

/// Data payload wrapped by `aya::maps::lpm_trie::Key<LpmV6Data>`.
/// Total LPM key size = 4 (prefixlen) + 20 = 24 bytes, matching `struct lpm_v6_key`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct LpmV6Data {
    pub uid_be: u32,
    pub addr: [u8; 16],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub struct L4PortRange {
    pub start: u16,
    pub end: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct L4RuleVal {
    pub action: u8,
    pub proto_mask: u8,
    pub allow_all_ports: u8,
    pub range_count: u8,
    pub ranges: [L4PortRange; MAX_L4_PORT_RANGES],
}

impl Default for L4RuleVal {
    fn default() -> Self {
        Self {
            action: 0,
            proto_mask: 0,
            allow_all_ports: 0,
            range_count: 0,
            ranges: [L4PortRange::default(); MAX_L4_PORT_RANGES],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub struct OrigDstVal {
    pub uid: u32,
    pub pid: u32,
    pub family: u8,
    pub _pad: u8,
    pub orig_port: u16,
    pub orig_ip: [u32; 4],
    pub sock_cookie: u64,
    pub comm: [u8; 16],
}

impl OrigDstVal {
    pub fn orig_ip_addr(&self) -> IpAddr {
        decode_ip(self.family, self.orig_ip)
    }

    pub fn comm_str(&self) -> String {
        decode_comm(&self.comm)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct PeerTupleKey {
    pub family: u32,
    pub client_port: u16,
    pub _pad: u16,
    pub client_ip: [u32; 4],
}

impl PeerTupleKey {
    pub fn from_peer_addr(peer: std::net::SocketAddr) -> Self {
        match peer {
            std::net::SocketAddr::V4(v4) => Self {
                family: 4,
                client_port: v4.port(),
                _pad: 0,
                client_ip: [u32::from_ne_bytes(v4.ip().octets()), 0, 0, 0],
            },
            std::net::SocketAddr::V6(v6) => {
                let octets = v6.ip().octets();
                let mut words = [0u32; 4];
                for i in 0..4 {
                    words[i] = u32::from_ne_bytes([
                        octets[i * 4],
                        octets[i * 4 + 1],
                        octets[i * 4 + 2],
                        octets[i * 4 + 3],
                    ]);
                }
                Self {
                    family: 6,
                    client_port: v6.port(),
                    _pad: 0,
                    client_ip: words,
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub struct RawAuditEvent {
    pub ts_ns: u64,
    pub uid: u32,
    pub pid: u32,
    pub family: u8,
    pub proto: u8,
    pub action: u8,
    pub reason: u8,
    pub dst_port: u16,
    pub _pad: u16,
    pub dst_ip: [u32; 4],
    pub comm: [u8; 16],
}

#[cfg(target_os = "linux")]
unsafe impl aya::Pod for PolicyVal {}
#[cfg(target_os = "linux")]
unsafe impl aya::Pod for LpmV4Data {}
#[cfg(target_os = "linux")]
unsafe impl aya::Pod for LpmV6Data {}
#[cfg(target_os = "linux")]
unsafe impl aya::Pod for L4RuleVal {}
#[cfg(target_os = "linux")]
unsafe impl aya::Pod for OrigDstVal {}
#[cfg(target_os = "linux")]
unsafe impl aya::Pod for PeerTupleKey {}
#[cfg(target_os = "linux")]
unsafe impl aya::Pod for RawAuditEvent {}

pub fn raw_audit_from_bytes(bytes: &[u8]) -> Option<RawAuditEvent> {
    if bytes.len() < std::mem::size_of::<RawAuditEvent>() {
        return None;
    }
    let mut ev = RawAuditEvent::default();
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            (&mut ev as *mut RawAuditEvent).cast::<u8>(),
            std::mem::size_of::<RawAuditEvent>(),
        );
    }
    Some(ev)
}

pub fn decode_comm(comm: &[u8; 16]) -> String {
    let end = comm.iter().position(|&b| b == 0).unwrap_or(comm.len());
    String::from_utf8_lossy(&comm[..end]).into_owned()
}

pub fn decode_ip(family: u8, words: [u32; 4]) -> IpAddr {
    if family == 4 {
        IpAddr::V4(Ipv4Addr::from(words[0].to_ne_bytes()))
    } else {
        let mut octets = [0u8; 16];
        for (idx, word) in words.iter().enumerate() {
            octets[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_ne_bytes());
        }
        IpAddr::V6(Ipv6Addr::from(octets))
    }
}

pub fn audit_action_str(action: u8) -> &'static str {
    match action {
        AUDIT_ACTION_ALLOW => "allow",
        AUDIT_ACTION_DENY => "deny",
        AUDIT_ACTION_REDIRECT => "redirect",
        _ => "unknown",
    }
}

pub fn audit_reason_str(reason: u8) -> &'static str {
    match reason {
        AUDIT_REASON_DENY_ALL => "deny_all",
        AUDIT_REASON_BLOCK_QUIC => "block_quic",
        AUDIT_REASON_BLOCK_SSRF => "block_private_ssrf",
        AUDIT_REASON_NO_L4_RULE => "no_l4_allow_rule",
        AUDIT_REASON_PORT_NOT_ALLOWED => "port_not_allowed",
        AUDIT_REASON_PROTO_MISMATCH => "proto_mismatch",
        AUDIT_REASON_L4_ALLOW => "l4_allow",
        AUDIT_REASON_DNS_ALLOW => "dns_allow",
        AUDIT_REASON_L7_REDIRECT => "l7_redirect",
        AUDIT_REASON_LOOPBACK_ALLOW => "loopback_allow",
        AUDIT_REASON_UNSUPPORTED_PROTO => "unsupported_proto",
        _ => "none",
    }
}

pub fn audit_proto_str(proto: u8) -> &'static str {
    match proto {
        IPPROTO_ICMP => "icmp",
        IPPROTO_TCP => "tcp",
        IPPROTO_UDP => "udp",
        IPPROTO_ICMPV6 => "icmpv6",
        _ => "other",
    }
}

pub fn decode_audit_event(
    raw: &RawAuditEvent,
    operator_id: String,
    ts_ms: i64,
) -> EbpfAuditEvent {
    let ip = decode_ip(raw.family, raw.dst_ip);
    let dst = match ip {
        IpAddr::V4(v4) => format!("{v4}:{}", raw.dst_port),
        IpAddr::V6(v6) => format!("[{v6}]:{}", raw.dst_port),
    };
    EbpfAuditEvent {
        ts_ms,
        operator_id,
        uid: raw.uid,
        pid: raw.pid,
        comm: decode_comm(&raw.comm),
        layer: "l4".into(),
        proto: audit_proto_str(raw.proto).into(),
        dst,
        host: None,
        method: None,
        path: None,
        decision: audit_action_str(raw.action).into(),
        reason: Some(audit_reason_str(raw.reason).into()),
    }
}

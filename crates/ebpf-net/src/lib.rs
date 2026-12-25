//! Linux eBPF CO-RE L4 & transparent L7 (`HTTP/1.1`, `HTTP/2`, `gRPC`, `TLS`)
//! egress isolation engine for per-Operator network containment (strictly zero `iptables`).

pub mod abi;
pub mod compiler;
pub mod l7;
pub mod probe;

#[cfg(target_os = "linux")]
pub mod engine;
#[cfg(target_os = "linux")]
pub mod runtime;

#[cfg(test)]
mod compiler_tests;

pub use abi::{
    decode_audit_event, raw_audit_from_bytes, L4PortRange, L4RuleVal, LpmV4Data, LpmV6Data,
    OrigDstVal, PeerTupleKey, PolicyVal, RawAuditEvent,
};
pub use compiler::{
    compile_operator_policy, CompileOptions, CompiledLpmV4Key, CompiledLpmV6Key, CompiledUidPolicy,
    DEFAULT_L7_PORTS, SSRF_DENY_CIDRS_V4, SSRF_DENY_CIDRS_V6,
};
pub use l7::{
    AuditLogStore, L7HttpDecision, L7PolicyStore, MitmCaAuthority, OperatorL7Policy, TlsSniDecision,
};
pub use probe::{
    probe_ebpf_environment, EbpfProbeReport, DEFAULT_BPFFS_PATH, DEFAULT_CGROUP_V2_PATH,
};

#[cfg(target_os = "linux")]
pub use engine::{EbpfNetEngine, PeerOrigDstLookup, CGROUP_HOOK_PROGRAMS};
#[cfg(target_os = "linux")]
pub use l7::{
    L7ProxyServer, L7ServerConfig, OrigDstResolver, PoolKey, UpstreamPool, UpstreamPoolStats,
};
#[cfg(target_os = "linux")]
pub use runtime::{AuditStats, EbpfRuntime, EbpfRuntimeConfig};

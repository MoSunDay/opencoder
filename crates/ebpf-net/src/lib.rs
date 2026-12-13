//! Linux eBPF CO-RE L4 & transparent L7-redirect egress isolation engine for
//! per-Operator network containment (strictly zero `iptables`/`nftables`).

pub mod abi;
pub mod compiler;
pub mod probe;

#[cfg(target_os = "linux")]
pub mod engine;

#[cfg(test)]
mod compiler_tests;

pub use abi::{
    decode_audit_event, raw_audit_from_bytes, L4PortRange, L4RuleVal, LpmV4Data, LpmV6Data,
    OrigDstVal, PolicyVal, RawAuditEvent,
};
pub use compiler::{
    compile_operator_policy, CompileOptions, CompiledLpmV4Key, CompiledLpmV6Key,
    CompiledUidPolicy, DEFAULT_L7_PORTS, SSRF_DENY_CIDRS_V4, SSRF_DENY_CIDRS_V6,
};
pub use probe::{probe_ebpf_environment, EbpfProbeReport, DEFAULT_BPFFS_PATH, DEFAULT_CGROUP_V2_PATH};

#[cfg(target_os = "linux")]
pub use engine::{EbpfNetEngine, CGROUP_HOOK_PROGRAMS};

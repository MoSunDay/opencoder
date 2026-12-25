//! Transparent L7 HTTP/1.1, HTTP/2 (`h2` / `h2c` / `gRPC`) & TLS (`SniOnly` / `MitmL7`)
//! policy engine paired with Linux eBPF `cgroup/connect` + `sockops` redirection.

pub mod http_handler;
pub mod mitm_ca;
pub mod policy;
pub mod sanitize;
#[cfg(target_os = "linux")]
pub mod server;
pub mod tls_parse;
pub mod upstream_pool;

#[cfg(test)]
mod tests;

pub use mitm_ca::{build_upstream_tls_config, MitmCaAuthority};
pub use policy::{
    evaluate_l7_http, evaluate_tls_sni, host_matches_pattern, is_raw_ip_host, normalize_host,
    path_matches_prefix, AuditLogStore, L7HttpDecision, L7PolicyStore, OperatorL7Policy,
    TlsSniDecision,
};
#[cfg(target_os = "linux")]
pub use server::{L7ProxyServer, L7ServerConfig, OrigDstResolver};
pub use tls_parse::{
    detect_protocol, parse_tls_client_hello, probe_protocol, DetectedL7Protocol, ProtocolProbe,
    TlsClientHello,
};
pub use upstream_pool::{PoolKey, UpstreamPool, UpstreamPoolStats};

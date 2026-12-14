//! Persistent Linux-user Operator identity, filesystem path grant, and eBPF
//! L4/L7 egress network isolation protocol models shared by core, store,
//! control, worker, ebpf-net, and cli.

#[cfg(test)]
mod tests;
mod validate;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use validate::{
    is_forbidden_system_path, is_reserved_linux_username, validate_cidr, validate_egress_policy,
    validate_home_dir, validate_linux_username, validate_operator_name, validate_operator_spec,
    validate_path_grant,
};

/// Canonical Operator ID for a node's built-in unrestricted `root` Operator.
/// Uses only `[A-Za-z0-9_-]` so it passes `valid_id` cleanly without URL escaping.
pub fn root_operator_id(node_id: &str) -> String {
    format!("op-root-{node_id}")
}

/// Permission tier of an Operator on its owning Linux node.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperatorRole {
    /// Built-in node-level unrestricted `root` (uid=0, full fs & network).
    Root,
    /// Persistent dedicated Linux user (`1 Linux user = 1 Operator`) isolated
    /// by kernel DAC, POSIX ACLs, NO_NEW_PRIVS, and eBPF L4/L7 egress rules.
    Isolated,
}

/// Access mode for an extra path granted to an isolated Operator via POSIX ACL.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathGrantMode {
    Ro,
    Rw,
}

/// Declarative extra directory/file grant outside `/home/<operator>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathGrant {
    pub path: String,
    pub mode: PathGrantMode,
}

/// Transport protocol selector for eBPF L4 egress allowlist rules.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum L4Proto {
    Tcp,
    Udp,
    #[default]
    Both,
}

/// Inclusive port range (`1..=65535`, `start <= end`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PortRange {
    pub start: u16,
    pub end: u16,
}

impl PortRange {
    pub const fn single(port: u16) -> Self {
        Self {
            start: port,
            end: port,
        }
    }
}

/// Four-layer (TCP/UDP/DNS/QUIC/SSRF) eBPF egress rule set.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct L4EgressRule {
    #[serde(default)]
    pub cidrs: Vec<String>,
    #[serde(default)]
    pub ports: Vec<PortRange>,
    #[serde(default)]
    pub proto: L4Proto,
    #[serde(default = "default_true")]
    pub allow_dns: bool,
    /// Block RFC1918/link-local/cloud metadata (e.g. 169.254.169.254) unless
    /// explicitly matched by an allowlist CIDR.
    #[serde(default = "default_true")]
    pub block_private_ssrf: bool,
    /// Block UDP/443 (QUIC/HTTP3) so clients cannot bypass eBPF L7 inspection.
    #[serde(default = "default_true")]
    pub block_quic: bool,
}

impl Default for L4EgressRule {
    fn default() -> Self {
        Self {
            cidrs: Vec::new(),
            ports: Vec::new(),
            proto: L4Proto::Tcp,
            allow_dns: true,
            block_private_ssrf: true,
            block_quic: true,
        }
    }
}

/// Application-layer protocol governed by the eBPF transparent L7 engine.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum L7Proto {
    Http1,
    Http2,
    Grpc,
}

/// TLS inspection mode for HTTPS egress rules.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TlsInspectMode {
    /// Non-invasive ClientHello SNI + ALPN domain allowlist check (default).
    #[default]
    SniOnly,
    /// Full TLS termination with Operator-scoped isolated CA for HTTP/1.1 &
    /// HTTP/2 method/path/header enforcement.
    MitmL7,
}

/// Seven-layer HTTP/1.1, HTTP/2 (h2/h2c/gRPC) & TLS policy rule.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct L7HttpRule {
    /// Exact hostnames or wildcard patterns (`*.example.com`).
    pub hosts: Vec<String>,
    /// Allowed HTTP methods (`GET`, `POST`, ...). Empty means any method.
    #[serde(default)]
    pub methods: Vec<String>,
    /// Allowed URI path prefixes (must start with `/`). Empty means any path.
    #[serde(default)]
    pub path_prefixes: Vec<String>,
    /// Enabled L7 protocols (`http1`, `http2`, `grpc`).
    #[serde(default = "default_l7_protocols")]
    pub protocols: Vec<L7Proto>,
    #[serde(default)]
    pub tls_mode: TlsInspectMode,
}

/// Outbound network isolation policy enforced strictly via Linux eBPF (no iptables).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum EgressPolicy {
    /// Unrestricted outbound connectivity (always used by built-in `root`).
    #[default]
    Full,
    /// Drop all non-loopback egress at kernel `cgroup/connect` & `sendmsg`.
    DenyAll,
    /// Enforce explicit eBPF L4 CIDR/port rules and/or transparent L7 HTTP/1.1,
    /// HTTP/2, gRPC & TLS SNI rules.
    Enforced {
        #[serde(default)]
        l4: L4EgressRule,
        #[serde(default)]
        l7: Vec<L7HttpRule>,
    },
}

/// Compact summary badge for UI/CLI display.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EgressMode {
    Full,
    DenyAll,
    Enforced,
}

impl EgressPolicy {
    pub fn mode(&self) -> EgressMode {
        match self {
            Self::Full => EgressMode::Full,
            Self::DenyAll => EgressMode::DenyAll,
            Self::Enforced { .. } => EgressMode::Enforced,
        }
    }
}

/// Live node-side eBPF isolation engine telemetry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct EbpfHealth {
    #[serde(default)]
    pub driver: String,
    #[serde(default)]
    pub btf_available: bool,
    #[serde(default)]
    pub cgroup_v2: bool,
    #[serde(default)]
    pub attached_hooks: Vec<String>,
    #[serde(default)]
    pub active_policy_entries: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l7_proxy_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Structured audit record emitted from the eBPF RingBuf (L4) or L7 engine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EbpfAuditEvent {
    pub ts_ms: i64,
    pub operator_id: String,
    pub uid: u32,
    pub pid: u32,
    #[serde(default)]
    pub comm: String,
    pub layer: String,
    pub proto: String,
    pub dst: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Full persisted/frozen specification of one node-scoped Operator.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OperatorSpec {
    pub id: String,
    pub node_id: String,
    pub name: String,
    pub role: OperatorRole,
    pub linux_username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gid: Option<u32>,
    pub home_dir: String,
    #[serde(default)]
    pub path_grants: Vec<PathGrant>,
    #[serde(default)]
    pub egress_policy: EgressPolicy,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_error: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

impl OperatorSpec {
    /// Construct the built-in unrestricted `root` Operator for `node_id`.
    pub fn builtin_root(node_id: &str, now_ms: i64) -> Self {
        Self {
            id: root_operator_id(node_id),
            node_id: node_id.to_owned(),
            name: "root".into(),
            role: OperatorRole::Root,
            linux_username: "root".into(),
            uid: Some(0),
            gid: Some(0),
            home_dir: "/root".into(),
            path_grants: Vec::new(),
            egress_policy: EgressPolicy::Full,
            enabled: true,
            health_error: None,
            created_at: now_ms,
            updated_at: now_ms,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_operator_spec(self)
    }

    pub fn summary(&self) -> OperatorSummary {
        OperatorSummary {
            id: self.id.clone(),
            node_id: self.node_id.clone(),
            name: self.name.clone(),
            role: self.role,
            linux_username: self.linux_username.clone(),
            uid: self.uid,
            home_dir: self.home_dir.clone(),
            enabled: self.enabled,
            egress_mode: self.egress_policy.mode(),
            path_grant_count: self.path_grants.len(),
            health_error: self.health_error.clone(),
        }
    }
}

/// Compact Operator descriptor returned for `/agent#chat` selectors and node reports.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OperatorSummary {
    pub id: String,
    pub node_id: String,
    pub name: String,
    pub role: OperatorRole,
    pub linux_username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<u32>,
    pub home_dir: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub egress_mode: EgressMode,
    #[serde(default)]
    pub path_grant_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_error: Option<String>,
}

/// Node maintenance report of active Operators and eBPF isolation health.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct OperatorNodeReport {
    #[serde(default)]
    pub operators: Vec<OperatorSummary>,
    #[serde(default)]
    pub ebpf_health: EbpfHealth,
}

/// Control → Node maintenance payload for creating/provisioning an Operator.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProvisionOperatorRequest {
    pub spec: OperatorSpec,
}

/// Control → Node maintenance payload for updating an existing Operator's grants/policy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateOperatorRequest {
    pub spec: OperatorSpec,
    #[serde(default)]
    pub previous_path_grants: Vec<PathGrant>,
}

/// Control → Node maintenance payload for deleting an Operator.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeleteOperatorRequest {
    pub id: String,
    pub linux_username: String,
    pub home_dir: String,
    #[serde(default)]
    pub path_grants: Vec<PathGrant>,
    #[serde(default)]
    pub purge_home: bool,
}

/// Extract a frozen [`OperatorSpec`] stored inside an [`Assignment::definition`] JSON object.
pub fn operator_spec_from_definition(
    definition: Option<&Value>,
) -> Result<Option<OperatorSpec>, serde_json::Error> {
    let Some(val) = definition.and_then(|d| d.get("operator_spec")) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    serde_json::from_value(val.clone()).map(Some)
}

fn default_true() -> bool {
    true
}

fn default_l7_protocols() -> Vec<L7Proto> {
    vec![L7Proto::Http1, L7Proto::Http2]
}

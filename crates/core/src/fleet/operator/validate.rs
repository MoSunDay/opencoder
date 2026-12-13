//! Pure validation rules for Operator names, Linux accounts, filesystem path
//! grants, and eBPF L4/L7 network policies.

use super::{EgressPolicy, L7HttpRule, OperatorRole, OperatorSpec, PathGrant};
use crate::fleet::valid_id;
use std::net::IpAddr;
use std::path::{Component, Path};
use std::str::FromStr;

const RESERVED_LINUX_USERS: &[&str] = &[
    "root",
    "daemon",
    "bin",
    "sys",
    "sync",
    "games",
    "man",
    "lp",
    "mail",
    "news",
    "uucp",
    "proxy",
    "www-data",
    "backup",
    "list",
    "irc",
    "gnats",
    "nobody",
    "nogroup",
    "systemd-network",
    "systemd-resolve",
    "systemd-timesync",
    "messagebus",
    "sshd",
    "syslog",
    "tss",
    "uuidd",
    "tcpdump",
    "polkitd",
    "postfix",
    "ntp",
    "chrony",
];

const FORBIDDEN_SYSTEM_PREFIXES: &[&str] = &[
    "/",
    "/etc",
    "/root",
    "/proc",
    "/sys",
    "/dev",
    "/boot",
    "/run",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/usr",
];

const VALID_HTTP_METHODS: &[&str] = &[
    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS",
];

pub fn is_reserved_linux_username(username: &str) -> bool {
    RESERVED_LINUX_USERS.contains(&username)
}

pub fn is_forbidden_system_path(raw: &str) -> bool {
    let trimmed = raw.trim_end_matches('/');
    let norm = if trimmed.is_empty() { "/" } else { trimmed };
    FORBIDDEN_SYSTEM_PREFIXES.iter().any(|&prefix| {
        if prefix == "/" {
            norm == "/"
        } else {
            norm == prefix || norm.starts_with(&format!("{prefix}/"))
        }
    })
}

pub fn validate_operator_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 32 {
        return Err("operator name must be 1..=32 characters".into());
    }
    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_lowercase() {
        return Err("operator name must start with a lowercase ASCII letter".into());
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
    {
        return Err(
            "operator name may contain only lowercase letters, digits, '-' or '_'".into(),
        );
    }
    Ok(())
}

pub fn validate_linux_username(username: &str, role: OperatorRole) -> Result<(), String> {
    if role == OperatorRole::Root {
        if username != "root" {
            return Err("root operator must use linux_username 'root'".into());
        }
        return Ok(());
    }
    validate_operator_name(username)
        .map_err(|e| e.replace("operator name", "linux_username"))?;
    if is_reserved_linux_username(username) {
        return Err(format!(
            "linux_username '{username}' is a reserved system account"
        ));
    }
    Ok(())
}

fn validate_safe_abs_path(label: &str, path: &str) -> Result<(), String> {
    if path.is_empty() || path.contains('\0') || path.len() > 1024 {
        return Err(format!("{label} is empty, contains NUL, or exceeds 1024 bytes"));
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(format!("{label} must be an absolute path: {path}"));
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(format!("{label} must not contain '..': {path}"));
        }
    }
    Ok(())
}

pub fn validate_home_dir(home_dir: &str, role: OperatorRole) -> Result<(), String> {
    validate_safe_abs_path("home_dir", home_dir)?;
    if role == OperatorRole::Root {
        if home_dir != "/root" {
            return Err("root operator home_dir must be '/root'".into());
        }
        return Ok(());
    }
    if is_forbidden_system_path(home_dir) {
        return Err(format!(
            "isolated operator home_dir '{home_dir}' cannot target a system directory"
        ));
    }
    let trimmed = home_dir.trim_end_matches('/');
    if !trimmed.starts_with("/home/") || trimmed == "/home" {
        return Err(format!(
            "isolated operator home_dir must live under /home/<user>: {home_dir}"
        ));
    }
    Ok(())
}

pub fn validate_path_grant(grant: &PathGrant) -> Result<(), String> {
    validate_safe_abs_path("path_grant.path", &grant.path)?;
    if is_forbidden_system_path(&grant.path) {
        return Err(format!(
            "path_grant cannot target sensitive system path '{}'",
            grant.path
        ));
    }
    Ok(())
}

pub fn validate_cidr(cidr: &str) -> Result<(), String> {
    let Some((ip_part, prefix_part)) = cidr.split_once('/') else {
        return Err(format!("invalid CIDR '{cidr}': expected <ip>/<prefix>"));
    };
    let ip = IpAddr::from_str(ip_part)
        .map_err(|_| format!("invalid IP address in CIDR '{cidr}'"))?;
    let prefix: u8 = prefix_part
        .parse()
        .map_err(|_| format!("invalid prefix length in CIDR '{cidr}'"))?;
    let max = match ip {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    if prefix > max {
        return Err(format!(
            "CIDR '{cidr}' prefix length {prefix} exceeds max {max}"
        ));
    }
    Ok(())
}

fn validate_host_pattern(host: &str) -> Result<(), String> {
    let trimmed = host.trim();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(format!("invalid L7 host pattern '{host}'"));
    }
    if trimmed.contains("://") || trimmed.contains('/') || trimmed.contains(char::is_whitespace) {
        return Err(format!(
            "L7 host pattern '{host}' must be a hostname or '*.domain' without scheme/path"
        ));
    }
    let bare = trimmed.strip_prefix("*.").unwrap_or(trimmed);
    if bare.is_empty()
        || bare.contains('*')
        || bare.starts_with('.')
        || bare.ends_with('.')
        || !bare
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err(format!("invalid L7 host pattern '{host}'"));
    }
    Ok(())
}

fn validate_l7_rule(rule: &L7HttpRule) -> Result<(), String> {
    if rule.hosts.is_empty() {
        return Err("L7 HTTP rule must specify at least one host pattern".into());
    }
    for host in &rule.hosts {
        validate_host_pattern(host)?;
    }
    if rule.protocols.is_empty() {
        return Err("L7 HTTP rule must enable at least one protocol (http1/http2/grpc)".into());
    }
    for method in &rule.methods {
        if !VALID_HTTP_METHODS.contains(&method.as_str()) {
            return Err(format!(
                "unsupported L7 HTTP method '{method}' (use uppercase standard HTTP method)"
            ));
        }
    }
    for prefix in &rule.path_prefixes {
        if !prefix.starts_with('/') || prefix.contains('\0') || prefix.contains(char::is_whitespace)
        {
            return Err(format!(
                "L7 path_prefix '{prefix}' must start with '/' and contain no whitespace"
            ));
        }
    }
    Ok(())
}

pub fn validate_egress_policy(policy: &EgressPolicy, role: OperatorRole) -> Result<(), String> {
    if role == OperatorRole::Root && !matches!(policy, EgressPolicy::Full) {
        return Err("built-in root operator must keep egress_policy 'full'".into());
    }
    if let EgressPolicy::Enforced { l4, l7 } = policy {
        for cidr in &l4.cidrs {
            validate_cidr(cidr)?;
        }
        for range in &l4.ports {
            if range.start == 0 || range.start > range.end {
                return Err(format!(
                    "invalid port range {}-{} (must be 1..=65535 with start <= end)",
                    range.start, range.end
                ));
            }
        }
        for rule in l7 {
            validate_l7_rule(rule)?;
        }
    }
    Ok(())
}

pub fn validate_operator_spec(spec: &OperatorSpec) -> Result<(), String> {
    if !valid_id(&spec.id) {
        return Err("invalid operator id".into());
    }
    if !valid_id(&spec.node_id) {
        return Err("invalid node_id".into());
    }
    validate_operator_name(&spec.name)?;
    if spec.role == OperatorRole::Root && spec.name != "root" {
        return Err("root operator must have name 'root'".into());
    }
    if spec.role == OperatorRole::Isolated && spec.name == "root" {
        return Err("isolated operator cannot use reserved name 'root'".into());
    }
    if spec.role == OperatorRole::Isolated && spec.uid == Some(0) {
        return Err("isolated operator cannot bind uid 0".into());
    }
    validate_linux_username(&spec.linux_username, spec.role)?;
    validate_home_dir(&spec.home_dir, spec.role)?;
    for grant in &spec.path_grants {
        validate_path_grant(grant)?;
    }
    validate_egress_policy(&spec.egress_policy, spec.role)?;
    Ok(())
}

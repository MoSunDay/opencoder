//! Pure functional L7 HTTP/1.1, HTTP/2, gRPC & TLS SNI policy evaluation,
//! lock-free `ArcSwap` policy table, and unified L4+L7 structured audit store.

use arc_swap::ArcSwap;
use opencoder_core::fleet::{EbpfAuditEvent, L7HttpRule, L7Proto, TlsInspectMode};
use std::collections::{BTreeMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

/// Per-Operator L7 policy snapshot evaluated on every intercepted connection/stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorL7Policy {
    pub operator_id: String,
    pub rules: Vec<L7HttpRule>,
    pub block_private_ssrf: bool,
}

/// Lock-free hot-swappable per-UID L7 policy table (zero connection disruption on update).
#[derive(Default)]
pub struct L7PolicyStore {
    inner: ArcSwap<BTreeMap<u32, Arc<OperatorL7Policy>>>,
}

impl L7PolicyStore {
    pub fn new() -> Self {
        Self {
            inner: ArcSwap::from_pointee(BTreeMap::new()),
        }
    }

    pub fn get(&self, uid: u32) -> Option<Arc<OperatorL7Policy>> {
        self.inner.load().get(&uid).cloned()
    }

    pub fn set(&self, uid: u32, policy: OperatorL7Policy) {
        let mut next = (**self.inner.load()).clone();
        next.insert(uid, Arc::new(policy));
        self.inner.store(Arc::new(next));
    }

    pub fn remove(&self, uid: u32) {
        let mut next = (**self.inner.load()).clone();
        next.remove(&uid);
        self.inner.store(Arc::new(next));
    }

    pub fn replace_all(&self, policies: BTreeMap<u32, OperatorL7Policy>) {
        let wrapped = policies
            .into_iter()
            .map(|(uid, p)| (uid, Arc::new(p)))
            .collect();
        self.inner.store(Arc::new(wrapped));
    }

    pub fn len(&self) -> usize {
        self.inner.load().len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.load().is_empty()
    }
}

/// Unified bounded ring buffer holding both kernel L4 RingBuf and L7 proxy audit events.
pub struct AuditLogStore {
    events: Mutex<VecDeque<EbpfAuditEvent>>,
    max_entries: usize,
}

impl AuditLogStore {
    pub fn new(max_entries: usize) -> Self {
        Self {
            events: Mutex::new(VecDeque::with_capacity(max_entries.min(4096))),
            max_entries: max_entries.max(16),
        }
    }

    pub fn push(&self, event: EbpfAuditEvent) {
        if let Ok(mut guard) = self.events.lock() {
            if guard.len() >= self.max_entries {
                guard.pop_front();
            }
            guard.push_back(event);
        }
    }

    pub fn extend<I: IntoIterator<Item = EbpfAuditEvent>>(&self, iter: I) {
        if let Ok(mut guard) = self.events.lock() {
            for event in iter {
                if guard.len() >= self.max_entries {
                    guard.pop_front();
                }
                guard.push_back(event);
            }
        }
    }

    pub fn recent(&self, operator_id: Option<&str>, limit: usize) -> Vec<EbpfAuditEvent> {
        let Ok(guard) = self.events.lock() else {
            return Vec::new();
        };
        let iter = guard
            .iter()
            .rev()
            .filter(|ev| operator_id.is_none_or(|id| ev.operator_id == id))
            .take(limit)
            .cloned();
        let mut rows: Vec<_> = iter.collect();
        rows.reverse();
        rows
    }

    pub fn drain_all(&self) -> Vec<EbpfAuditEvent> {
        let Ok(mut guard) = self.events.lock() else {
            return Vec::new();
        };
        guard.drain(..).collect()
    }
}

/// Strip optional `:port`, lowercase, and remove trailing DNS root dot.
pub fn normalize_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return None;
    }
    let without_port = if let Some(rest) = trimmed.strip_prefix('[') {
        let end = rest.find(']')?;
        &rest[..end]
    } else if let Some((host, port)) = trimmed.rsplit_once(':') {
        if port.chars().all(|c| c.is_ascii_digit()) && !host.contains(':') {
            host
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    let clean = without_port.trim_end_matches('.').to_ascii_lowercase();
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

pub fn is_raw_ip_host(normalized_host: &str) -> bool {
    normalized_host
        .trim_matches(|c| c == '[' || c == ']')
        .parse::<IpAddr>()
        .is_ok()
}

/// Match normalized lowercase hostname against an exact or `*.domain` wildcard pattern.
pub fn host_matches_pattern(normalized_host: &str, pattern: &str) -> bool {
    let pat = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    if pat.is_empty() {
        return false;
    }
    if let Some(suffix) = pat.strip_prefix("*.") {
        if normalized_host.len() <= suffix.len() + 1 {
            return false;
        }
        normalized_host.ends_with(suffix)
            && normalized_host.as_bytes()[normalized_host.len() - suffix.len() - 1] == b'.'
    } else {
        normalized_host == pat
    }
}

/// Match request path (stripping query string) against an allowed prefix while
/// rejecting path traversal (`..`) and partial segment lookalikes (`/apiv2` != `/api`).
pub fn path_matches_prefix(raw_path: &str, prefix: &str) -> bool {
    let path_only = raw_path.split('?').next().unwrap_or(raw_path);
    if !path_only.starts_with('/')
        || path_only.contains('\0')
        || path_only.contains('\\')
        || path_only.split('/').any(|seg| seg == "..")
    {
        return false;
    }
    let clean_prefix = prefix.trim();
    if clean_prefix == "/" {
        return true;
    }
    let norm_prefix = clean_prefix.trim_end_matches('/');
    if path_only == norm_prefix {
        return true;
    }
    path_only.starts_with(norm_prefix)
        && path_only.as_bytes().get(norm_prefix.len()) == Some(&b'/')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L7HttpDecision {
    Allow,
    Deny(&'static str),
}

/// Pure L7 HTTP/1.1, HTTP/2 & gRPC request evaluator.
/// Blocks raw IP Host/`:authority`, enforces `SNI == Host` anti-domain-fronting,
/// and validates protocol, method, and path prefix allowlists.
pub fn evaluate_l7_http(
    policy: &OperatorL7Policy,
    proto: L7Proto,
    raw_host: Option<&str>,
    method: &str,
    path: &str,
    tls_sni: Option<&str>,
) -> L7HttpDecision {
    let Some(host) = raw_host.and_then(normalize_host) else {
        return L7HttpDecision::Deny("missing_host");
    };
    if is_raw_ip_host(&host) {
        return L7HttpDecision::Deny("raw_ip_host_denied");
    }
    if let Some(sni_raw) = tls_sni {
        let Some(sni) = normalize_host(sni_raw) else {
            return L7HttpDecision::Deny("invalid_tls_sni");
        };
        if sni != host {
            return L7HttpDecision::Deny("sni_host_mismatch");
        }
    }

    let upper_method = method.to_ascii_uppercase();
    let mut host_matched = false;
    let mut proto_matched = false;
    let mut method_matched = false;

    for rule in &policy.rules {
        if !rule.hosts.iter().any(|p| host_matches_pattern(&host, p)) {
            continue;
        }
        host_matched = true;
        if !rule.protocols.contains(&proto) {
            continue;
        }
        proto_matched = true;
        if !rule.methods.is_empty()
            && !rule
                .methods
                .iter()
                .any(|m| m.eq_ignore_ascii_case(&upper_method))
        {
            continue;
        }
        method_matched = true;
        if rule.path_prefixes.is_empty()
            || rule
                .path_prefixes
                .iter()
                .any(|prefix| path_matches_prefix(path, prefix))
        {
            return L7HttpDecision::Allow;
        }
    }

    if !host_matched {
        L7HttpDecision::Deny("host_not_allowed")
    } else if !proto_matched {
        L7HttpDecision::Deny("protocol_not_allowed")
    } else if !method_matched {
        L7HttpDecision::Deny("method_not_allowed")
    } else {
        L7HttpDecision::Deny("path_not_allowed")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsSniDecision {
    AllowPassthrough,
    TerminateMitm,
    Deny(&'static str),
}

/// Pure TLS ClientHello SNI evaluator choosing between deny, `SniOnly` passthrough,
/// and `MitmL7` TLS termination (strictest matching rule wins).
pub fn evaluate_tls_sni(policy: &OperatorL7Policy, raw_sni: Option<&str>) -> TlsSniDecision {
    let Some(sni) = raw_sni.and_then(normalize_host) else {
        return TlsSniDecision::Deny("missing_tls_sni");
    };
    if is_raw_ip_host(&sni) {
        return TlsSniDecision::Deny("raw_ip_sni_denied");
    }

    let mut matched_sni_only = false;
    for rule in &policy.rules {
        if rule.hosts.iter().any(|p| host_matches_pattern(&sni, p)) {
            match rule.tls_mode {
                TlsInspectMode::MitmL7 => return TlsSniDecision::TerminateMitm,
                TlsInspectMode::SniOnly => matched_sni_only = true,
            }
        }
    }

    if matched_sni_only {
        TlsSniDecision::AllowPassthrough
    } else {
        TlsSniDecision::Deny("sni_host_not_allowed")
    }
}

/// Verify that `orig_ip` belongs to the DNS records (or test overrides) for `host`
/// to prevent forged Host/SNI domain fronting toward an unrelated IP.
pub async fn verify_host_dns_binding(
    host: &str,
    orig_ip: IpAddr,
    overrides: &BTreeMap<String, Vec<IpAddr>>,
) -> bool {
    let norm = match normalize_host(host) {
        Some(h) => h,
        None => return false,
    };
    if let Some(expected) = overrides.get(&norm) {
        return expected.contains(&orig_ip);
    }
    let matched = match tokio::net::lookup_host((norm.as_str(), 0)).await {
        Ok(addrs) => addrs.map(|sa| sa.ip()).any(|ip| ip == orig_ip),
        Err(_) => false,
    };
    matched
}

//! Node-side bridge between `Worker` lifecycle and `opencoder-ebpf-net` (04-3):
//! startup probe + bpffs pinned attach + full Operator reconciliation, O(1) atomic
//! hot-updates on Operator CRUD, async RingBuf audit telemetry, and fail-closed
//! diagnostics when kernel eBPF capabilities are unavailable.

use crate::runtime::EbpfWorkerConfig;
use opencoder_core::fleet::{EbpfHealth, EgressPolicy, OperatorRole, OperatorSpec};
use serde_json::{json, Value};

#[cfg(target_os = "linux")]
use opencoder_ebpf_net::{probe_ebpf_environment, EbpfRuntime, EbpfRuntimeConfig, L7ServerConfig};
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::Arc;

fn requires_ebpf_enforcement(spec: &OperatorSpec) -> bool {
    spec.role == OperatorRole::Isolated
        && spec.enabled
        && !matches!(spec.egress_policy, EgressPolicy::Full)
}

fn mark_fail_closed(operators: &mut [OperatorSpec], reason: &str) {
    for spec in operators.iter_mut() {
        if requires_ebpf_enforcement(spec) {
            let msg = format!("eBPF network isolation unavailable: {reason}");
            spec.health_error = Some(match &spec.health_error {
                Some(prev) if !prev.is_empty() && !prev.contains(&msg) => format!("{prev}; {msg}"),
                _ => msg,
            });
        }
    }
}

pub(crate) struct NodeEbpfState {
    #[cfg(target_os = "linux")]
    runtime: Option<Arc<EbpfRuntime>>,
    fallback_health: EbpfHealth,
    unavailable_reason: Option<String>,
}

impl NodeEbpfState {
    /// Probe kernel eBPF readiness, idempotently attach/replace pinned bpffs links,
    /// start the L7 proxy + async RingBuf consumer, and reconcile all persisted Operators.
    /// When eBPF is unavailable, fails closed on any non-`Full` isolated Operator.
    pub(crate) async fn initialize(
        node_id: &str,
        cfg: &EbpfWorkerConfig,
        mut operators: Vec<OperatorSpec>,
    ) -> (Self, Vec<OperatorSpec>) {
        if !cfg.enabled {
            let reason = "eBPF egress isolation disabled by node configuration".to_owned();
            let health = EbpfHealth {
                driver: "disabled".into(),
                last_error: Some(reason.clone()),
                ..Default::default()
            };
            mark_fail_closed(&mut operators, &reason);
            return (
                Self {
                    #[cfg(target_os = "linux")]
                    runtime: None,
                    fallback_health: health,
                    unavailable_reason: Some(reason),
                },
                operators,
            );
        }

        #[cfg(not(target_os = "linux"))]
        {
            let _ = node_id;
            let reason = "Linux eBPF egress isolation is unsupported on this OS".to_owned();
            let health = EbpfHealth {
                driver: "unsupported".into(),
                last_error: Some(reason.clone()),
                ..Default::default()
            };
            mark_fail_closed(&mut operators, &reason);
            (
                Self {
                    fallback_health: health,
                    unavailable_reason: Some(reason),
                },
                operators,
            )
        }

        #[cfg(target_os = "linux")]
        {
            let probe = probe_ebpf_environment(&cfg.cgroup_path);
            if let Some(err) = probe.error.clone() {
                tracing::warn!(node_id, error = %err, "eBPF egress isolation unavailable on node");
                mark_fail_closed(&mut operators, &err);
                return (
                    Self {
                        runtime: None,
                        fallback_health: probe.to_health(Vec::new(), 0),
                        unavailable_reason: Some(err),
                    },
                    operators,
                );
            }

            let pin_dir = cfg.pin_dir.clone().or_else(|| {
                probe
                    .bpffs_mounted
                    .then(|| PathBuf::from(format!("/sys/fs/bpf/opencoder/{node_id}")))
            });

            let rt_cfg = EbpfRuntimeConfig {
                cgroup_path: cfg.cgroup_path.clone(),
                pin_dir,
                l7_config: L7ServerConfig::default(),
                audit_capacity: 4096,
                ca_label: node_id.to_owned(),
                audit_allow: false,
            };

            match EbpfRuntime::start(rt_cfg).await {
                Ok(rt) => {
                    if let Err(err) = rt.reconcile_all(&operators) {
                        tracing::error!(node_id, error = %err, "initial eBPF policy reconciliation failed");
                        mark_fail_closed(&mut operators, &err.to_string());
                    }
                    let health = rt.health();
                    tracing::info!(
                        node_id,
                        hooks = health.attached_hooks.len(),
                        l7_port = ?health.l7_proxy_port,
                        active_policies = health.active_policy_entries,
                        "node eBPF CO-RE L4+L7 isolation engine ready"
                    );
                    (
                        Self {
                            runtime: Some(Arc::new(rt)),
                            fallback_health: health,
                            unavailable_reason: None,
                        },
                        operators,
                    )
                }
                Err(err) => {
                    let msg = format!("{err:#}");
                    tracing::error!(node_id, error = %msg, "failed to start eBPF isolation engine");
                    mark_fail_closed(&mut operators, &msg);
                    let mut health = probe.to_health(Vec::new(), 0);
                    health.last_error = Some(msg.clone());
                    (
                        Self {
                            runtime: None,
                            fallback_health: health,
                            unavailable_reason: Some(msg),
                        },
                        operators,
                    )
                }
            }
        }
    }

    /// Fail-closed preflight check before provisioning or updating a non-`Full` Operator.
    pub(crate) fn require_ready_for_policy(&self, spec: &OperatorSpec) -> Result<(), String> {
        if !requires_ebpf_enforcement(spec) {
            return Ok(());
        }
        if let Some(reason) = &self.unavailable_reason {
            return Err(format!("eBPF egress isolation unavailable: {reason}"));
        }
        Ok(())
    }

    /// O(1) atomic hot-update of BPF Maps & `ArcSwap` L7 policy for one Operator.
    pub(crate) fn sync_operator(&self, spec: &OperatorSpec) -> Result<(), String> {
        self.require_ready_for_policy(spec)?;
        #[cfg(target_os = "linux")]
        if let Some(rt) = &self.runtime {
            rt.sync_operator(spec)
                .map_err(|e| format!("failed to sync eBPF policy for '{}': {e:#}", spec.id))?;
        }
        Ok(())
    }

    /// Atomically remove BPF Map & L7 policy entries when an Operator is deleted/disabled.
    pub(crate) fn remove_operator(&self, uid: Option<u32>, operator_id: &str) {
        #[cfg(target_os = "linux")]
        if let Some(rt) = &self.runtime {
            if let Err(err) = rt.remove_operator(uid, operator_id) {
                tracing::warn!(operator_id, error = %err, "failed to clear eBPF policy on delete");
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (uid, operator_id);
        }
    }

    /// Reconcile full Operator manifest into BPF Maps & L7 policy table.
    pub(crate) fn reconcile_all(&self, operators: &mut [OperatorSpec]) {
        #[cfg(target_os = "linux")]
        if let Some(rt) = &self.runtime {
            if let Err(err) = rt.reconcile_all(operators) {
                mark_fail_closed(operators, &err.to_string());
            }
            return;
        }
        if let Some(reason) = &self.unavailable_reason {
            mark_fail_closed(operators, reason);
        }
    }

    pub(crate) fn health(&self) -> EbpfHealth {
        #[cfg(target_os = "linux")]
        if let Some(rt) = &self.runtime {
            return rt.health();
        }
        self.fallback_health.clone()
    }

    pub(crate) fn telemetry_for(&self, operator_id: &str, limit: usize) -> Value {
        let health = self.health();
        #[cfg(target_os = "linux")]
        if let Some(rt) = &self.runtime {
            let stats = rt.audit_stats(Some(operator_id));
            let recent = rt.audit_events(Some(operator_id), limit);
            return json!({
                "ebpf_health": health,
                "audit_stats": stats,
                "recent_audit_events": recent,
            });
        }
        let _ = (operator_id, limit);
        json!({
            "ebpf_health": health,
            "audit_stats": { "total": 0, "allowed": 0, "denied": 0, "redirected": 0 },
            "recent_audit_events": [],
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn keep_pins_on_drop(&self) {
        if let Some(rt) = &self.runtime {
            rt.keep_pins_on_drop();
        }
    }

    pub(crate) fn shutdown(&self) {
        #[cfg(target_os = "linux")]
        if let Some(rt) = &self.runtime {
            rt.shutdown();
        }
    }
}

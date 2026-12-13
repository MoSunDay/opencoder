//! Async production eBPF runtime combining `EbpfNetEngine` (BPF Maps + bpffs links),
//! `L7ProxyServer` (`ArcSwap` L7 policies + MITM CA), and an epoll-driven background
//! `OP_AUDIT_RINGBUF` consumer feeding the unified per-Operator audit store.

#![cfg(target_os = "linux")]

use crate::abi::{decode_audit_event, raw_audit_from_bytes};
use crate::compiler::CompileOptions;
use crate::engine::EbpfNetEngine;
use crate::l7::{
    AuditLogStore, L7PolicyStore, L7ProxyServer, L7ServerConfig, MitmCaAuthority, OperatorL7Policy,
};
use crate::probe::DEFAULT_CGROUP_V2_PATH;
use anyhow::{anyhow, Result};
use arc_swap::ArcSwap;
use aya::maps::{MapData, RingBuf};
use opencoder_core::fleet::{EbpfAuditEvent, EbpfHealth, EgressPolicy, OperatorRole, OperatorSpec};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::unix::AsyncFd;
use tokio::task::JoinHandle;

#[derive(Debug, Clone)]
pub struct EbpfRuntimeConfig {
    pub cgroup_path: PathBuf,
    pub pin_dir: Option<PathBuf>,
    pub l7_config: L7ServerConfig,
    pub audit_capacity: usize,
    pub ca_label: String,
    pub audit_allow: bool,
}

impl Default for EbpfRuntimeConfig {
    fn default() -> Self {
        Self {
            cgroup_path: PathBuf::from(DEFAULT_CGROUP_V2_PATH),
            pin_dir: None,
            l7_config: L7ServerConfig::default(),
            audit_capacity: 4096,
            ca_label: "node".into(),
            audit_allow: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditStats {
    pub total: u64,
    pub allowed: u64,
    pub denied: u64,
    pub redirected: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_denied_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_ms: Option<i64>,
}

/// Complete node-side eBPF L4 + L7 runtime with O(1) hot updates and async RingBuf auditing.
pub struct EbpfRuntime {
    engine: Mutex<EbpfNetEngine>,
    l7_policies: Arc<L7PolicyStore>,
    audit: Arc<AuditLogStore>,
    uid_to_operator: Arc<ArcSwap<BTreeMap<u32, String>>>,
    ca: Arc<MitmCaAuthority>,
    l7_server: Mutex<Option<L7ProxyServer>>,
    ringbuf_task: Mutex<Option<JoinHandle<()>>>,
}

impl EbpfRuntime {
    pub async fn start(config: EbpfRuntimeConfig) -> Result<Self> {
        let mut engine = EbpfNetEngine::attach_with_pin(
            &config.cgroup_path,
            config.pin_dir,
            CompileOptions {
                allow_loopback_in_deny_all: true,
                l7_redirect_port: 0,
                l7_redirect_port6: 0,
                audit_allow: config.audit_allow,
            },
        )?;

        let l7_policies = Arc::new(L7PolicyStore::new());
        let audit = Arc::new(AuditLogStore::new(config.audit_capacity));
        let uid_to_operator = Arc::new(ArcSwap::from_pointee(BTreeMap::new()));
        let ca = Arc::new(MitmCaAuthority::generate(&config.ca_label)?);

        let server = L7ProxyServer::start(
            engine.peer_orig_dst_lookup(),
            Arc::clone(&l7_policies),
            Arc::clone(&audit),
            Arc::clone(&ca),
            config.l7_config,
        )
        .await?;

        engine.set_compile_options(CompileOptions {
            allow_loopback_in_deny_all: true,
            l7_redirect_port: server.port_v4(),
            l7_redirect_port6: server.port_v6().unwrap_or(0),
            audit_allow: config.audit_allow,
        });

        let rb = engine.take_audit_ringbuf()?;
        let ringbuf_task = spawn_ringbuf_consumer(
            rb,
            Arc::clone(&uid_to_operator),
            Arc::clone(&audit),
        )?;

        Ok(Self {
            engine: Mutex::new(engine),
            l7_policies,
            audit,
            uid_to_operator,
            ca,
            l7_server: Mutex::new(Some(server)),
            ringbuf_task: Mutex::new(Some(ringbuf_task)),
        })
    }

    /// Atomically hot-update BPF Maps and `ArcSwap` L7 policy for one Operator (O(1),
    /// never detaching eBPF programs or interrupting sibling Operators).
    pub fn sync_operator(&self, spec: &OperatorSpec) -> Result<()> {
        if spec.role == OperatorRole::Root {
            return Ok(());
        }
        let Some(uid) = spec.uid.filter(|&u| u != 0) else {
            return Ok(());
        };
        if !spec.enabled {
            return self.remove_operator(Some(uid), &spec.id);
        }

        // 1. Update uid -> operator_id mapping for RingBuf audit attribution.
        {
            let mut next = (**self.uid_to_operator.load()).clone();
            next.insert(uid, spec.id.clone());
            self.uid_to_operator.store(Arc::new(next));
        }

        // 2. Atomically swap L7 policy snapshot BEFORE flipping kernel BPF redirect flags.
        match &spec.egress_policy {
            EgressPolicy::Enforced { l4, l7 } if !l7.is_empty() => {
                self.l7_policies.set(
                    uid,
                    OperatorL7Policy {
                        operator_id: spec.id.clone(),
                        rules: l7.clone(),
                        block_private_ssrf: l4.block_private_ssrf,
                    },
                );
            }
            _ => {
                self.l7_policies.remove(uid);
            }
        }

        // 3. O(1) BPF Map update (LPM Trie entries + atomic OP_POLICY_MAP flip).
        let mut engine = self
            .engine
            .lock()
            .map_err(|_| anyhow!("eBPF engine mutex poisoned"))?;
        engine.apply_policy(uid, &spec.egress_policy)?;
        Ok(())
    }

    /// Atomically remove BPF Map entries and L7 policy for a deleted/disabled Operator.
    pub fn remove_operator(&self, uid: Option<u32>, operator_id: &str) -> Result<()> {
        let resolved_uid = uid.or_else(|| {
            self.uid_to_operator
                .load()
                .iter()
                .find_map(|(&u, id)| (id == operator_id).then_some(u))
        });
        let Some(uid) = resolved_uid.filter(|&u| u != 0) else {
            return Ok(());
        };

        self.l7_policies.remove(uid);
        {
            let mut next = (**self.uid_to_operator.load()).clone();
            next.remove(&uid);
            self.uid_to_operator.store(Arc::new(next));
        }
        let mut engine = self
            .engine
            .lock()
            .map_err(|_| anyhow!("eBPF engine mutex poisoned"))?;
        engine.remove_policy(uid)?;
        Ok(())
    }

    /// Full reconciliation against desired node Operator specs (used at `Worker::open`
    /// restart and `operator_reconcile`). Updates active Operators and sweeps stale UIDs.
    pub fn reconcile_all(&self, specs: &[OperatorSpec]) -> Result<()> {
        let mut desired_uids = BTreeSet::new();
        for spec in specs {
            if spec.role == OperatorRole::Root {
                continue;
            }
            if let Some(uid) = spec.uid.filter(|&u| u != 0) {
                if spec.enabled {
                    desired_uids.insert(uid);
                }
                self.sync_operator(spec)?;
            }
        }

        let stale_uids: Vec<u32> = {
            let engine = self
                .engine
                .lock()
                .map_err(|_| anyhow!("eBPF engine mutex poisoned"))?;
            engine
                .tracked_uids()
                .into_iter()
                .filter(|u| !desired_uids.contains(u))
                .collect()
        };
        for uid in stale_uids {
            let _ = self.remove_operator(Some(uid), "");
        }
        Ok(())
    }

    /// Configure custom TCP destination ports redirected to the L7 engine.
    pub fn set_l7_ports(&self, ports: &[u16]) -> Result<()> {
        let mut engine = self
            .engine
            .lock()
            .map_err(|_| anyhow!("eBPF engine mutex poisoned"))?;
        engine.set_l7_ports(ports)
    }

    pub fn health(&self) -> EbpfHealth {
        match self.engine.lock() {
            Ok(engine) => engine.health(),
            Err(_) => EbpfHealth {
                driver: "ebpf-co-re-aya".into(),
                last_error: Some("eBPF engine mutex poisoned".into()),
                ..Default::default()
            },
        }
    }

    pub fn ca_cert_pem(&self) -> &str {
        self.ca.ca_cert_pem()
    }

    pub fn audit_events(&self, operator_id: Option<&str>, limit: usize) -> Vec<EbpfAuditEvent> {
        self.audit.recent(operator_id, limit)
    }

    pub fn audit_stats(&self, operator_id: Option<&str>) -> AuditStats {
        let events = self.audit.recent(operator_id, 4096);
        let mut stats = AuditStats::default();
        for ev in events {
            stats.total += 1;
            stats.last_event_ms = Some(ev.ts_ms);
            match ev.decision.as_str() {
                "allow" => stats.allowed += 1,
                "deny" => {
                    stats.denied += 1;
                    stats.last_denied_reason = ev.reason.clone();
                }
                "redirect" => stats.redirected += 1,
                _ => {}
            }
        }
        stats
    }

    /// Leave bpffs pinned links intact on drop (crash simulation helper for tests).
    pub fn keep_pins_on_drop(&self) {
        if let Ok(mut engine) = self.engine.lock() {
            engine.keep_pins_on_drop();
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut task) = self.ringbuf_task.lock() {
            if let Some(handle) = task.take() {
                handle.abort();
            }
        }
        if let Ok(mut srv) = self.l7_server.lock() {
            if let Some(server) = srv.take() {
                server.shutdown();
            }
        }
    }
}

impl Drop for EbpfRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn drain_ringbuf_into_store(
    rb: &mut RingBuf<MapData>,
    uid_to_operator: &ArcSwap<BTreeMap<u32, String>>,
    audit: &AuditLogStore,
) {
    let map = uid_to_operator.load();
    while let Some(item) = rb.next() {
        if let Some(raw) = raw_audit_from_bytes(&item) {
            let op_id = map
                .get(&raw.uid)
                .cloned()
                .unwrap_or_else(|| format!("uid-{}", raw.uid));
            let ts_ms = chrono::Utc::now().timestamp_millis();
            audit.push(decode_audit_event(&raw, op_id, ts_ms));
        }
    }
}

fn spawn_ringbuf_consumer(
    rb: RingBuf<MapData>,
    uid_to_operator: Arc<ArcSwap<BTreeMap<u32, String>>>,
    audit: Arc<AuditLogStore>,
) -> Result<JoinHandle<()>> {
    let mut async_rb = AsyncFd::new(rb)?;
    Ok(tokio::spawn(async move {
        // Initial non-blocking drain before entering edge-triggered epoll wait.
        drain_ringbuf_into_store(async_rb.get_mut(), &uid_to_operator, &audit);
        loop {
            let mut guard = match async_rb.readable_mut().await {
                Ok(g) => g,
                Err(_) => break,
            };
            drain_ringbuf_into_store(guard.get_inner_mut(), &uid_to_operator, &audit);
            guard.clear_ready();
            // Catch any event published between final `next()` and `clear_ready()`.
            drain_ringbuf_into_store(async_rb.get_mut(), &uid_to_operator, &audit);
        }
    }))
}

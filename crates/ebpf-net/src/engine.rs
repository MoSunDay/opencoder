//! Linux eBPF CO-RE loader, cgroup v2 hook manager, LPM Trie rule manager,
//! and RingBuf audit reader built on pure-Rust `aya`.

#![cfg(target_os = "linux")]

use crate::abi::{
    raw_audit_from_bytes, L4RuleVal, LpmV4Data, LpmV6Data, OrigDstVal, PeerTupleKey, PolicyVal,
    RawAuditEvent,
};
use crate::compiler::{
    compile_operator_policy, CompileOptions, CompiledLpmV4Key, CompiledLpmV6Key, CompiledUidPolicy,
    DEFAULT_L7_PORTS,
};
use crate::probe::{probe_ebpf_environment, EbpfProbeReport};
use anyhow::{anyhow, Context, Result};
use aya::maps::{lpm_trie::Key as LpmKey, HashMap as BpfHashMap, LpmTrie, MapData, RingBuf};
use aya::programs::cgroup_sock_addr::CgroupSockAddrLinkId;
use aya::programs::sock_ops::SockOpsLinkId;
use aya::programs::{CgroupAttachMode, CgroupSockAddr, SockOps};
use aya::{Ebpf, EbpfLoader};
use opencoder_core::fleet::{EbpfHealth, EgressPolicy};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[repr(C, align(8))]
struct AlignedBpfObject<const N: usize>([u8; N]);

static EBPF_ELF_ALIGNED: AlignedBpfObject<
    { include_bytes!(concat!(env!("OUT_DIR"), "/operator_egress.bpf.o")).len() },
> = AlignedBpfObject(*include_bytes!(concat!(
    env!("OUT_DIR"),
    "/operator_egress.bpf.o"
)));

/// All six cgroup v2 socket hooks compiled into `operator_egress.bpf.o`.
pub const CGROUP_HOOK_PROGRAMS: &[(&str, &str)] = &[
    ("op_connect4", "cgroup/connect4"),
    ("op_connect6", "cgroup/connect6"),
    ("op_sendmsg4", "cgroup/sendmsg4"),
    ("op_sendmsg6", "cgroup/sendmsg6"),
    ("op_recvmsg4", "cgroup/recvmsg4"),
    ("op_recvmsg6", "cgroup/recvmsg6"),
    ("op_getpeername4", "cgroup/getpeername4"),
    ("op_getpeername6", "cgroup/getpeername6"),
];

/// Thread-safe handle to the kernel `OP_PEER_ORIG_DST` map shared with the L7 engine.
pub struct PeerOrigDstLookup {
    map: Mutex<BpfHashMap<MapData, PeerTupleKey, OrigDstVal>>,
}

impl PeerOrigDstLookup {
    /// Atomically look up and remove the kernel-recorded original destination for `peer`.
    pub fn take(&self, peer: SocketAddr) -> Result<Option<OrigDstVal>> {
        let key = PeerTupleKey::from_peer_addr(peer);
        let mut guard = self.map.lock().map_err(|_| anyhow!("peer orig_dst lock poisoned"))?;
        match guard.get(&key, 0) {
            Ok(val) => {
                let _ = guard.remove(&key);
                Ok(Some(val))
            }
            Err(aya::maps::MapError::KeyNotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

struct UidTrackedKeys {
    v4: Vec<CompiledLpmV4Key>,
    v6: Vec<CompiledLpmV6Key>,
}

/// Live Linux eBPF CO-RE L4/L7-redirect isolation engine bound to a cgroup v2 directory.
pub struct EbpfNetEngine {
    ebpf: Ebpf,
    cgroup_path: PathBuf,
    compile_opts: CompileOptions,
    probe: EbpfProbeReport,
    attached_hooks: Vec<String>,
    _link_ids: Vec<(&'static str, CgroupSockAddrLinkId)>,
    _sock_ops_link: SockOpsLinkId,
    peer_orig_dst: Arc<PeerOrigDstLookup>,
    tracked_uids: BTreeMap<u32, UidTrackedKeys>,
    l7_ports: BTreeSet<u16>,
}

impl EbpfNetEngine {
    /// Load the embedded CO-RE eBPF ELF, verify against the running Linux kernel,
    /// attach all six `cgroup/connect|sendmsg|recvmsg` hooks to `cgroup_path`,
    /// and populate default L7 redirect ports (`80, 443, 8080, 8443`).
    pub fn attach(cgroup_path: impl AsRef<Path>, compile_opts: CompileOptions) -> Result<Self> {
        let cgroup_path = cgroup_path.as_ref().to_path_buf();
        let probe = probe_ebpf_environment(&cgroup_path);
        if let Some(err) = &probe.error {
            return Err(anyhow!("eBPF environment check failed: {err}"));
        }

        let mut ebpf = EbpfLoader::new()
            .load(&EBPF_ELF_ALIGNED.0)
            .context("load CO-RE operator_egress eBPF ELF")?;

        let cgroup_file = File::open(&cgroup_path)
            .with_context(|| format!("open cgroup v2 directory {}", cgroup_path.display()))?;

        let mut attached_hooks = Vec::with_capacity(CGROUP_HOOK_PROGRAMS.len());
        let mut link_ids = Vec::with_capacity(CGROUP_HOOK_PROGRAMS.len());

        for &(prog_name, hook_label) in CGROUP_HOOK_PROGRAMS {
            let prog = ebpf
                .program_mut(prog_name)
                .ok_or_else(|| anyhow!("missing BPF program '{prog_name}' in ELF"))?;
            let sock_prog: &mut CgroupSockAddr = prog
                .try_into()
                .with_context(|| format!("program '{prog_name}' is not CgroupSockAddr"))?;
            sock_prog
                .load()
                .with_context(|| format!("kernel BPF verifier rejected '{prog_name}'"))?;
            let link_id = sock_prog
                .attach(&cgroup_file, CgroupAttachMode::Single)
                .with_context(|| {
                    format!(
                        "attach '{prog_name}' ({hook_label}) to {}",
                        cgroup_path.display()
                    )
                })?;
            attached_hooks.push(hook_label.to_owned());
            link_ids.push((prog_name, link_id));
        }

        let sock_ops_link = {
            let prog = ebpf
                .program_mut("op_sock_ops")
                .ok_or_else(|| anyhow!("missing BPF program 'op_sock_ops' in ELF"))?;
            let sock_ops: &mut SockOps = prog
                .try_into()
                .context("program 'op_sock_ops' is not SockOps")?;
            sock_ops
                .load()
                .context("kernel BPF verifier rejected 'op_sock_ops'")?;
            let id = sock_ops
                .attach(&cgroup_file, CgroupAttachMode::Single)
                .with_context(|| format!("attach 'op_sock_ops' to {}", cgroup_path.display()))?;
            attached_hooks.push("sockops".into());
            id
        };

        let peer_map_owned = ebpf
            .take_map("OP_PEER_ORIG_DST")
            .ok_or_else(|| anyhow!("missing OP_PEER_ORIG_DST map"))?;
        let peer_orig_dst = Arc::new(PeerOrigDstLookup {
            map: Mutex::new(BpfHashMap::try_from(peer_map_owned)?),
        });

        let mut engine = Self {
            ebpf,
            cgroup_path,
            compile_opts,
            probe,
            attached_hooks,
            _link_ids: link_ids,
            _sock_ops_link: sock_ops_link,
            peer_orig_dst,
            tracked_uids: BTreeMap::new(),
            l7_ports: BTreeSet::new(),
        };
        engine.set_l7_ports(DEFAULT_L7_PORTS)?;
        Ok(engine)
    }

    /// Shared handle for the L7 proxy to look up kernel-recorded original destinations.
    pub fn peer_orig_dst_lookup(&self) -> Arc<PeerOrigDstLookup> {
        Arc::clone(&self.peer_orig_dst)
    }

    pub fn cgroup_path(&self) -> &Path {
        &self.cgroup_path
    }

    pub fn compile_options(&self) -> CompileOptions {
        self.compile_opts
    }

    pub fn set_compile_options(&mut self, opts: CompileOptions) {
        self.compile_opts = opts;
    }

    /// Replace the set of TCP destination ports eligible for transparent L7 redirection.
    pub fn set_l7_ports(&mut self, ports: &[u16]) -> Result<()> {
        let next: BTreeSet<u16> = ports.iter().copied().filter(|&p| p > 0).collect();
        let mut map: BpfHashMap<_, u16, u8> = BpfHashMap::try_from(
            self.ebpf
                .map_mut("OP_L7_PORTS")
                .ok_or_else(|| anyhow!("missing OP_L7_PORTS map"))?,
        )?;
        for old in self.l7_ports.difference(&next) {
            let _ = map.remove(old);
        }
        for &port in &next {
            map.insert(&port, &1u8, 0)?;
        }
        self.l7_ports = next;
        Ok(())
    }

    /// Compile and atomically apply an Operator's [`EgressPolicy`] for `uid`.
    /// Updates LPM Trie rules first and then atomically flips `OP_POLICY_MAP[uid]`,
    /// removing any stale LPM keys left over from a previous policy revision.
    pub fn apply_policy(&mut self, uid: u32, policy: &EgressPolicy) -> Result<CompiledUidPolicy> {
        let compiled = compile_operator_policy(uid, policy, &self.compile_opts)
            .map_err(|e| anyhow!(e))?;
        self.apply_compiled(&compiled)?;
        Ok(compiled)
    }

    /// Apply a pre-compiled UID policy directly to BPF maps.
    pub fn apply_compiled(&mut self, compiled: &CompiledUidPolicy) -> Result<()> {
        if compiled.uid == 0 {
            return Ok(());
        }

        let new_v4_keys: BTreeSet<CompiledLpmV4Key> =
            compiled.v4_rules.iter().map(|(k, _)| *k).collect();
        let new_v6_keys: BTreeSet<CompiledLpmV6Key> =
            compiled.v6_rules.iter().map(|(k, _)| *k).collect();

        // 1. Insert/update all new IPv4 & IPv6 LPM Trie entries before updating OP_POLICY_MAP.
        {
            let mut v4_map: LpmTrie<_, LpmV4Data, L4RuleVal> = LpmTrie::try_from(
                self.ebpf
                    .map_mut("OP_L4_ALLOW_V4")
                    .ok_or_else(|| anyhow!("missing OP_L4_ALLOW_V4 map"))?,
            )?;
            for (k, v) in &compiled.v4_rules {
                v4_map.insert(&LpmKey::new(k.prefix_len, k.to_data()), v, 0)?;
            }
        }
        {
            let mut v6_map: LpmTrie<_, LpmV6Data, L4RuleVal> = LpmTrie::try_from(
                self.ebpf
                    .map_mut("OP_L4_ALLOW_V6")
                    .ok_or_else(|| anyhow!("missing OP_L4_ALLOW_V6 map"))?,
            )?;
            for (k, v) in &compiled.v6_rules {
                v6_map.insert(&LpmKey::new(k.prefix_len, k.to_data()), v, 0)?;
            }
        }

        // 2. Atomically flip OP_POLICY_MAP[uid].
        {
            let mut policy_map: BpfHashMap<_, u32, PolicyVal> = BpfHashMap::try_from(
                self.ebpf
                    .map_mut("OP_POLICY_MAP")
                    .ok_or_else(|| anyhow!("missing OP_POLICY_MAP map"))?,
            )?;
            policy_map.insert(&compiled.uid, &compiled.policy, 0)?;
        }

        // 3. Remove stale LPM keys from the previous policy revision.
        if let Some(prev) = self.tracked_uids.get(&compiled.uid) {
            let stale_v4: Vec<CompiledLpmV4Key> = prev
                .v4
                .iter()
                .copied()
                .filter(|k| !new_v4_keys.contains(k))
                .collect();
            let stale_v6: Vec<CompiledLpmV6Key> = prev
                .v6
                .iter()
                .copied()
                .filter(|k| !new_v6_keys.contains(k))
                .collect();

            if !stale_v4.is_empty() {
                let mut v4_map: LpmTrie<_, LpmV4Data, L4RuleVal> = LpmTrie::try_from(
                    self.ebpf
                        .map_mut("OP_L4_ALLOW_V4")
                        .ok_or_else(|| anyhow!("missing OP_L4_ALLOW_V4 map"))?,
                )?;
                for k in stale_v4 {
                    let _ = v4_map.remove(&LpmKey::new(k.prefix_len, k.to_data()));
                }
            }
            if !stale_v6.is_empty() {
                let mut v6_map: LpmTrie<_, LpmV6Data, L4RuleVal> = LpmTrie::try_from(
                    self.ebpf
                        .map_mut("OP_L4_ALLOW_V6")
                        .ok_or_else(|| anyhow!("missing OP_L4_ALLOW_V6 map"))?,
                )?;
                for k in stale_v6 {
                    let _ = v6_map.remove(&LpmKey::new(k.prefix_len, k.to_data()));
                }
            }
        }

        self.tracked_uids.insert(
            compiled.uid,
            UidTrackedKeys {
                v4: new_v4_keys.into_iter().collect(),
                v6: new_v6_keys.into_iter().collect(),
            },
        );
        Ok(())
    }

    /// Remove all BPF Map policy and LPM Trie entries owned by `uid`.
    pub fn remove_policy(&mut self, uid: u32) -> Result<()> {
        if uid == 0 {
            return Ok(());
        }
        {
            let mut policy_map: BpfHashMap<_, u32, PolicyVal> = BpfHashMap::try_from(
                self.ebpf
                    .map_mut("OP_POLICY_MAP")
                    .ok_or_else(|| anyhow!("missing OP_POLICY_MAP map"))?,
            )?;
            let _ = policy_map.remove(&uid);
        }
        if let Some(prev) = self.tracked_uids.remove(&uid) {
            if !prev.v4.is_empty() {
                let mut v4_map: LpmTrie<_, LpmV4Data, L4RuleVal> = LpmTrie::try_from(
                    self.ebpf
                        .map_mut("OP_L4_ALLOW_V4")
                        .ok_or_else(|| anyhow!("missing OP_L4_ALLOW_V4 map"))?,
                )?;
                for k in prev.v4 {
                    let _ = v4_map.remove(&LpmKey::new(k.prefix_len, k.to_data()));
                }
            }
            if !prev.v6.is_empty() {
                let mut v6_map: LpmTrie<_, LpmV6Data, L4RuleVal> = LpmTrie::try_from(
                    self.ebpf
                        .map_mut("OP_L4_ALLOW_V6")
                        .ok_or_else(|| anyhow!("missing OP_L4_ALLOW_V6 map"))?,
                )?;
                for k in prev.v6 {
                    let _ = v6_map.remove(&LpmKey::new(k.prefix_len, k.to_data()));
                }
            }
        }
        Ok(())
    }

    /// Look up kernel-recorded original destination for an L7-redirected socket cookie.
    pub fn lookup_orig_dst(&self, sock_cookie: u64) -> Result<Option<OrigDstVal>> {
        let map: BpfHashMap<_, u64, OrigDstVal> = BpfHashMap::try_from(
            self.ebpf
                .map("OP_ORIG_DST_MAP")
                .ok_or_else(|| anyhow!("missing OP_ORIG_DST_MAP map"))?,
        )?;
        match map.get(&sock_cookie, 0) {
            Ok(val) => Ok(Some(val)),
            Err(aya::maps::MapError::KeyNotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Non-blocking drain of all currently queued RingBuf audit events.
    pub fn drain_audit_events(&mut self) -> Result<Vec<RawAuditEvent>> {
        let mut rb = RingBuf::try_from(
            self.ebpf
                .map_mut("OP_AUDIT_RINGBUF")
                .ok_or_else(|| anyhow!("missing OP_AUDIT_RINGBUF map"))?,
        )?;
        let mut events = Vec::new();
        while let Some(item) = rb.next() {
            if let Some(ev) = raw_audit_from_bytes(&item) {
                events.push(ev);
            }
        }
        Ok(events)
    }

    /// Current engine health telemetry reported to the control plane.
    pub fn health(&self) -> EbpfHealth {
        let mut health = self
            .probe
            .to_health(self.attached_hooks.clone(), self.tracked_uids.len() as u64);
        if self.compile_opts.l7_redirect_port > 0 {
            health.l7_proxy_port = Some(self.compile_opts.l7_redirect_port);
        }
        health
    }
}

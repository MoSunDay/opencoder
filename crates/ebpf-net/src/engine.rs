//! Linux eBPF CO-RE loader, cgroup v2 hook manager, bpffs `BPF_LINK` pin/replace,
//! LPM Trie rule manager, and RingBuf audit reader built on pure-Rust `aya`.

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
use aya::programs::links::{FdLink, PinnedLink};
use aya::programs::{CgroupAttachMode, CgroupSkb, CgroupSkbAttachType, CgroupSockAddr, SockOps};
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

/// All eight cgroup_sock_addr hooks compiled into `operator_egress.bpf.o`.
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
        let mut guard = self
            .map
            .lock()
            .map_err(|_| anyhow!("peer orig_dst lock poisoned"))?;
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

enum OwnedLink {
    Unpinned(#[allow(dead_code)] FdLink),
    Pinned(PinnedLink),
}

fn replace_pin(fd_link: FdLink, pin_dir: Option<&Path>, prog_name: &str) -> Result<OwnedLink> {
    let Some(dir) = pin_dir else {
        return Ok(OwnedLink::Unpinned(fd_link));
    };
    std::fs::create_dir_all(dir)
        .with_context(|| format!("create bpffs pin directory {}", dir.display()))?;
    let pin_path = dir.join(format!("link_{prog_name}"));
    if pin_path.exists() {
        // Removing the stale bpffs pin entry immediately drops the previous
        // (e.g. crashed daemon's) kernel bpf_link refcount to 0 after our new link
        // is already attached — zero enforcement gap and zero leaked links.
        let _ = std::fs::remove_file(&pin_path);
    }
    let pinned = fd_link
        .pin(&pin_path)
        .with_context(|| format!("pin BPF link '{}' to {}", prog_name, pin_path.display()))?;
    Ok(OwnedLink::Pinned(pinned))
}

/// Live Linux eBPF CO-RE L4/L7-redirect isolation engine bound to a cgroup v2 directory.
pub struct EbpfNetEngine {
    ebpf: Ebpf,
    cgroup_path: PathBuf,
    pin_dir: Option<PathBuf>,
    unpin_on_drop: bool,
    compile_opts: CompileOptions,
    probe: EbpfProbeReport,
    attached_hooks: Vec<String>,
    links: Vec<OwnedLink>,
    peer_orig_dst: Arc<PeerOrigDstLookup>,
    tracked_uids: BTreeMap<u32, UidTrackedKeys>,
    l7_ports: BTreeSet<u16>,
}

impl EbpfNetEngine {
    /// Load CO-RE eBPF ELF and attach all 9 hooks without bpffs pinning (ephemeral).
    pub fn attach(cgroup_path: impl AsRef<Path>, compile_opts: CompileOptions) -> Result<Self> {
        Self::attach_with_pin(cgroup_path, None, compile_opts)
    }

    /// Load CO-RE eBPF ELF, attach all 9 hooks to `cgroup_path`, and optionally pin
    /// all `BPF_LINK`s under `pin_dir` (idempotently replacing any stale pins left
    /// behind by a crashed daemon so old BPF links never leak).
    pub fn attach_with_pin(
        cgroup_path: impl AsRef<Path>,
        pin_dir: Option<PathBuf>,
        compile_opts: CompileOptions,
    ) -> Result<Self> {
        let cgroup_path = cgroup_path.as_ref().to_path_buf();
        let probe = probe_ebpf_environment(&cgroup_path);
        if let Some(err) = &probe.error {
            return Err(anyhow!("eBPF environment check failed: {err}"));
        }

        let effective_pin_dir = pin_dir.filter(|_| probe.bpffs_mounted);

        let mut ebpf = EbpfLoader::new()
            .load(&EBPF_ELF_ALIGNED.0)
            .context("load CO-RE operator_egress eBPF ELF")?;

        let cgroup_file = File::open(&cgroup_path)
            .with_context(|| format!("open cgroup v2 directory {}", cgroup_path.display()))?;

        let mut attached_hooks = Vec::with_capacity(CGROUP_HOOK_PROGRAMS.len() + 2);
        let mut links = Vec::with_capacity(CGROUP_HOOK_PROGRAMS.len() + 2);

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
            let owned = sock_prog.take_link(link_id)?;
            let fd_link: FdLink = owned
                .try_into()
                .map_err(|e| anyhow!("convert '{prog_name}' link to FdLink: {e}"))?;
            links.push(replace_pin(
                fd_link,
                effective_pin_dir.as_deref(),
                prog_name,
            )?);
            attached_hooks.push(hook_label.to_owned());
        }

        {
            let prog = ebpf
                .program_mut("op_sock_ops")
                .ok_or_else(|| anyhow!("missing BPF program 'op_sock_ops' in ELF"))?;
            let sock_ops: &mut SockOps = prog
                .try_into()
                .context("program 'op_sock_ops' is not SockOps")?;
            sock_ops
                .load()
                .context("kernel BPF verifier rejected 'op_sock_ops'")?;
            let link_id = sock_ops
                .attach(&cgroup_file, CgroupAttachMode::Single)
                .with_context(|| format!("attach 'op_sock_ops' to {}", cgroup_path.display()))?;
            let owned = sock_ops.take_link(link_id)?;
            let fd_link: FdLink = owned
                .try_into()
                .map_err(|e| anyhow!("convert 'op_sock_ops' link to FdLink: {e}"))?;
            links.push(replace_pin(
                fd_link,
                effective_pin_dir.as_deref(),
                "op_sock_ops",
            )?);
            attached_hooks.push("sockops".into());
        }

        {
            let prog = ebpf
                .program_mut("op_cgroup_egress")
                .ok_or_else(|| anyhow!("missing BPF program 'op_cgroup_egress' in ELF"))?;
            let skb_prog: &mut CgroupSkb = prog
                .try_into()
                .context("program 'op_cgroup_egress' is not CgroupSkb")?;
            skb_prog
                .load()
                .context("kernel BPF verifier rejected 'op_cgroup_egress'")?;
            let link_id = skb_prog
                .attach(
                    &cgroup_file,
                    CgroupSkbAttachType::Egress,
                    CgroupAttachMode::Single,
                )
                .with_context(|| {
                    format!("attach 'op_cgroup_egress' to {}", cgroup_path.display())
                })?;
            let owned = skb_prog.take_link(link_id)?;
            let fd_link: FdLink = owned
                .try_into()
                .map_err(|e| anyhow!("convert 'op_cgroup_egress' link to FdLink: {e}"))?;
            links.push(replace_pin(
                fd_link,
                effective_pin_dir.as_deref(),
                "op_cgroup_egress",
            )?);
            attached_hooks.push("cgroup_skb/egress".into());
        }

        let peer_map_owned = ebpf
            .take_map("OP_PEER_ORIG_DST")
            .ok_or_else(|| anyhow!("missing OP_PEER_ORIG_DST map"))?;
        let peer_orig_dst = Arc::new(PeerOrigDstLookup {
            map: Mutex::new(BpfHashMap::try_from(peer_map_owned)?),
        });

        let mut engine = Self {
            ebpf,
            cgroup_path,
            pin_dir: effective_pin_dir,
            unpin_on_drop: true,
            compile_opts,
            probe,
            attached_hooks,
            links,
            peer_orig_dst,
            tracked_uids: BTreeMap::new(),
            l7_ports: BTreeSet::new(),
        };
        engine.set_l7_ports(DEFAULT_L7_PORTS)?;
        Ok(engine)
    }

    /// Leave bpffs pinned links intact when dropped (used by crash-recovery tests).
    pub fn keep_pins_on_drop(&mut self) {
        self.unpin_on_drop = false;
    }

    pub fn pin_dir(&self) -> Option<&Path> {
        self.pin_dir.as_deref()
    }

    /// Extract ownership of `OP_AUDIT_RINGBUF` for background epoll-driven async consumption.
    pub fn take_audit_ringbuf(&mut self) -> Result<RingBuf<MapData>> {
        let map = self
            .ebpf
            .take_map("OP_AUDIT_RINGBUF")
            .ok_or_else(|| anyhow!("OP_AUDIT_RINGBUF already taken or missing"))?;
        Ok(RingBuf::try_from(map)?)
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

    pub fn tracked_uids(&self) -> Vec<u32> {
        self.tracked_uids.keys().copied().collect()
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

    /// Compile and atomically apply an Operator's [`EgressPolicy`] for `uid` (O(1) hot update).
    pub fn apply_policy(&mut self, uid: u32, policy: &EgressPolicy) -> Result<CompiledUidPolicy> {
        let compiled =
            compile_operator_policy(uid, policy, &self.compile_opts).map_err(|e| anyhow!(e))?;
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

        {
            let mut policy_map: BpfHashMap<_, u32, PolicyVal> = BpfHashMap::try_from(
                self.ebpf
                    .map_mut("OP_POLICY_MAP")
                    .ok_or_else(|| anyhow!("missing OP_POLICY_MAP map"))?,
            )?;
            policy_map.insert(&compiled.uid, &compiled.policy, 0)?;
        }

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

impl Drop for EbpfNetEngine {
    fn drop(&mut self) {
        if self.unpin_on_drop {
            for link in self.links.drain(..) {
                if let OwnedLink::Pinned(pinned) = link {
                    let _ = pinned.unpin();
                }
            }
            if let Some(dir) = &self.pin_dir {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }
}

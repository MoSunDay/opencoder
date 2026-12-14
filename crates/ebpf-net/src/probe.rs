//! Pure host kernel/cgroup2/BTF/capability probing for Linux eBPF CO-RE readiness.

use opencoder_core::fleet::EbpfHealth;
use std::path::Path;

pub const DEFAULT_CGROUP_V2_PATH: &str = "/sys/fs/cgroup";
pub const DEFAULT_BPFFS_PATH: &str = "/sys/fs/bpf";
pub const VMLINUX_BTF_PATH: &str = "/sys/kernel/btf/vmlinux";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EbpfProbeReport {
    pub btf_available: bool,
    pub cgroup_v2: bool,
    pub bpffs_mounted: bool,
    pub has_bpf_caps: bool,
    pub kernel_release: String,
    pub error: Option<String>,
}

impl EbpfProbeReport {
    pub fn is_ready(&self) -> bool {
        self.btf_available && self.cgroup_v2 && self.has_bpf_caps && self.error.is_none()
    }

    pub fn to_health(&self, attached_hooks: Vec<String>, active_policy_entries: u64) -> EbpfHealth {
        EbpfHealth {
            driver: if cfg!(target_os = "linux") {
                "ebpf-co-re-aya".into()
            } else {
                "unsupported".into()
            },
            btf_available: self.btf_available,
            cgroup_v2: self.cgroup_v2,
            attached_hooks,
            active_policy_entries,
            l7_proxy_port: None,
            last_error: self.error.clone(),
        }
    }
}

#[cfg(target_os = "linux")]
fn parse_cap_eff_hex(proc_status: &str) -> Option<u64> {
    for line in proc_status.lines() {
        if let Some(rest) = line.strip_prefix("CapEff:") {
            return u64::from_str_radix(rest.trim(), 16).ok();
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn check_mount_fstype(target_prefix: &str, expected_fs: &str) -> bool {
    let Ok(mounts) = std::fs::read_to_string("/proc/mounts") else {
        return false;
    };
    mounts.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let _dev = parts.next();
        let mountpoint = parts.next();
        let fstype = parts.next();
        mountpoint == Some(target_prefix) && fstype == Some(expected_fs)
    })
}

/// Probe the local Linux kernel for CO-RE BTF, cgroup v2, bpffs, and BPF capabilities.
pub fn probe_ebpf_environment(cgroup_path: &Path) -> EbpfProbeReport {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cgroup_path;
        EbpfProbeReport {
            btf_available: false,
            cgroup_v2: false,
            bpffs_mounted: false,
            has_bpf_caps: false,
            kernel_release: std::env::consts::OS.into(),
            error: Some("Linux eBPF egress isolation is only supported on Linux hosts".into()),
        }
    }

    #[cfg(target_os = "linux")]
    {
        let btf_available = Path::new(VMLINUX_BTF_PATH).is_file();
        let cgroup_v2 =
            cgroup_path.is_dir() && check_mount_fstype(DEFAULT_CGROUP_V2_PATH, "cgroup2");
        let bpffs_mounted =
            Path::new(DEFAULT_BPFFS_PATH).is_dir() && check_mount_fstype(DEFAULT_BPFFS_PATH, "bpf");

        let euid = unsafe { libc::geteuid() };
        // CAP_NET_ADMIN = bit 12, CAP_SYS_ADMIN = bit 21, CAP_BPF = bit 39
        let cap_eff = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| parse_cap_eff_hex(&s))
            .unwrap_or(0);
        let has_net_admin = (cap_eff & (1u64 << 12)) != 0;
        let has_sys_or_bpf = (cap_eff & ((1u64 << 21) | (1u64 << 39))) != 0;
        let has_bpf_caps = euid == 0 || (has_net_admin && has_sys_or_bpf);

        let kernel_release = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|_| "unknown".into());

        let mut missing = Vec::new();
        if !btf_available {
            missing.push("missing /sys/kernel/btf/vmlinux (kernel BTF required)");
        }
        if !cgroup_v2 {
            missing.push("cgroup v2 not mounted at /sys/fs/cgroup");
        }
        if !has_bpf_caps {
            missing.push("insufficient privileges (requires root or CAP_BPF + CAP_NET_ADMIN)");
        }
        let error = if missing.is_empty() {
            None
        } else {
            Some(missing.join("; "))
        };

        EbpfProbeReport {
            btf_available,
            cgroup_v2,
            bpffs_mounted,
            has_bpf_caps,
            kernel_release,
            error,
        }
    }
}

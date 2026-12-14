mod admission;
pub(crate) mod capacity;
mod health;
pub(crate) mod persistence;
#[cfg(all(test, not(windows)))]
mod persistence_tests;
mod scheduling;
pub use capacity::HostBinding;
pub(crate) use scheduling::SchedulingState;

pub(crate) use admission::AdmissionState;
pub(crate) use health::capacity_error;
pub use health::{HealthReader, StorageCapacity};

use std::{path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug)]
pub struct DrainPolicy {
    pub natural_grace: Duration,
    pub cleanup_grace: Duration,
}

impl Default for DrainPolicy {
    fn default() -> Self {
        Self {
            natural_grace: Duration::from_secs(10 * 60),
            cleanup_grace: Duration::from_secs(30),
        }
    }
}

#[derive(Clone, Debug)]
pub struct EbpfWorkerConfig {
    pub enabled: bool,
    pub cgroup_path: PathBuf,
    pub pin_dir: Option<PathBuf>,
}

impl Default for EbpfWorkerConfig {
    fn default() -> Self {
        let enabled = match std::env::var("OPENCODER_EBPF_ENABLED") {
            Ok(v) => !matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off"
            ),
            Err(_) => cfg!(target_os = "linux"),
        };
        let cgroup_path = std::env::var("OPENCODER_EBPF_CGROUP_PATH")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_ebpf_cgroup_path);
        let pin_dir = std::env::var("OPENCODER_EBPF_PIN_DIR")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from);
        Self {
            enabled,
            cgroup_path,
            pin_dir,
        }
    }
}

#[derive(Clone)]
pub struct WorkerRuntime {
    pub drain: DrainPolicy,
    pub health: HealthReader,
    pub ebpf: EbpfWorkerConfig,
}

impl Default for WorkerRuntime {
    fn default() -> Self {
        Self {
            drain: DrainPolicy::default(),
            health: Arc::new(health::read_storage_capacity),
            ebpf: EbpfWorkerConfig::default(),
        }
    }
}

fn parse_proc_self_cgroup_v2_rel(content: &str) -> Option<&str> {
    content.lines().find_map(|line| {
        let rel = line.strip_prefix("0::")?.trim();
        let trimmed = rel.trim_start_matches('/');
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

/// Prefer the current process's own delegated systemd cgroup v2 directory (when
/// running inside a non-root cgroup such as `opencoder-agent@node04.service`) so
/// multiple agent instances on the same host maintain isolated eBPF hook sets
/// without affecting sibling services; fall back to `/sys/fs/cgroup` otherwise.
fn default_ebpf_cgroup_path() -> PathBuf {
    let root = PathBuf::from(opencoder_ebpf_net::DEFAULT_CGROUP_V2_PATH);
    #[cfg(target_os = "linux")]
    if let Ok(raw) = std::fs::read_to_string("/proc/self/cgroup") {
        if let Some(rel) = parse_proc_self_cgroup_v2_rel(&raw) {
            let candidate = root.join(rel);
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    root
}

#[cfg(test)]
mod ebpf_cgroup_tests {
    use super::parse_proc_self_cgroup_v2_rel;

    #[test]
    fn parses_systemd_delegated_cgroup_and_skips_root() {
        assert_eq!(
            parse_proc_self_cgroup_v2_rel(
                "0::/system.slice/system-opencoder\x2dagent.slice/opencoder-agent@node04.service
"
            ),
            Some("system.slice/system-opencoder\x2dagent.slice/opencoder-agent@node04.service")
        );
        assert_eq!(
            parse_proc_self_cgroup_v2_rel(
                "0::/
"
            ),
            None
        );
    }
}

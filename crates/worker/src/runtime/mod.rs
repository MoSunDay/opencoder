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
        Self {
            enabled: cfg!(target_os = "linux"),
            cgroup_path: PathBuf::from(opencoder_ebpf_net::DEFAULT_CGROUP_V2_PATH),
            pin_dir: None,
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

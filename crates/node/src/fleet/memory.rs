//! Memory capacity and availability for the heartbeat. A finite cgroup limit
//! wins over host totals; host procfs still bounds the result. `None` always
//! means "unknown" (no usable source), never a synthetic zero.
use std::path::Path;

const KIB: u64 = 1024;
/// cgroup v1 reports a PAGE_COUNTER_MAX-derived value for "unlimited".
const V1_UNLIMITED: u64 = 1 << 50;
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// `MemTotal` / `MemAvailable` of `/proc/meminfo` (kB) as `(capacity, available)` bytes.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let capacity = meminfo_kib(text, "MemTotal")?.checked_mul(KIB)?;
    let available = meminfo_kib(text, "MemAvailable")?.checked_mul(KIB)?;
    Some((capacity, available))
}

fn meminfo_kib(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim() == key)
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|kib| kib.parse().ok())
}

/// cgroup v2 `memory.max`: `max` is unlimited and `0` is not a usable capacity.
pub fn cgroup_v2_limit(text: &str) -> Option<u64> {
    let limit = text.trim().parse::<u64>().ok()?;
    (limit > 0).then_some(limit)
}

/// cgroup v1 `memory.limit_in_bytes`: the kernel shows the PAGE_COUNTER_MAX
/// range for unlimited installs; `0` is unusable as well.
pub fn cgroup_v1_limit(text: &str) -> Option<u64> {
    let limit = text.trim().parse::<u64>().ok()?;
    (limit > 0 && limit < V1_UNLIMITED).then_some(limit)
}

/// Bytes a cgroup can still allocate; usage above the limit saturates at 0.
pub fn remaining(capacity: u64, used: u64) -> u64 {
    capacity.saturating_sub(used)
}

/// Folds the cgroup reading and the host reading into the reported pair.
/// Capacity is the finite cgroup limit, else host `MemTotal`; availability
/// is the cgroup remainder min'ed with host `MemAvailable` when both are known.
pub fn combine(cgroup: Option<(u64, u64)>, host: Option<(u64, u64)>) -> Option<(u64, u64)> {
    let (capacity, available) = match (cgroup, host) {
        (Some((limit, left)), Some((_, free))) => (limit, left.min(free)),
        (Some((limit, left)), None) => (limit, left),
        (None, Some((total, free))) => (total, free),
        (None, None) => return None,
    };
    Some((capacity, available.min(capacity)))
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn bytes(path: &Path, file: &str) -> Option<u64> {
    read(&path.join(file)).and_then(|text| text.trim().parse().ok())
}

/// cgroup v2: the tightest finite `memory.max` across the leaf and its
/// ancestors (a parent may impose a stricter limit), paired with the nearest
/// readable `memory.current` — the leaf already counts every descendant.
fn cgroup_v2() -> Option<(u64, u64)> {
    let relative = read(Path::new("/proc/self/cgroup"))?
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?
        .trim()
        .trim_start_matches('/')
        .to_owned();
    let root = Path::new(CGROUP_ROOT);
    let mut current = root.join(&relative);
    let mut limit: Option<u64> = None;
    let mut used: Option<u64> = None;
    while current.starts_with(root) {
        let finite = read(&current.join("memory.max")).and_then(|text| cgroup_v2_limit(&text));
        if let Some(value) = finite {
            limit = Some(limit.map_or(value, |tightest| tightest.min(value)));
        }
        if used.is_none() {
            used = bytes(&current, "memory.current");
        }
        if !current.pop() {
            break;
        }
    }
    let limit = limit?;
    Some((limit, remaining(limit, used?)))
}

/// cgroup v1: the memory controller is commonly mounted here.
fn cgroup_v1() -> Option<(u64, u64)> {
    let root = Path::new(CGROUP_ROOT).join("memory");
    let limit =
        read(&root.join("memory.limit_in_bytes")).and_then(|text| cgroup_v1_limit(&text))?;
    let used = bytes(&root, "memory.usage_in_bytes")?;
    Some((limit, remaining(limit, used)))
}

fn host() -> Option<(u64, u64)> {
    read(Path::new("/proc/meminfo")).and_then(|text| parse_meminfo(&text))
}

/// `(capacity, available)` for this node: a few small procfs/sysfs reads per
/// heartbeat. `None` when neither source yields a usable pair.
pub fn probe() -> Option<(u64, u64)> {
    combine(cgroup_v2().or_else(cgroup_v1), host())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = "MemTotal:        8000000 kB\nMemFree:         2000000 kB\nMemAvailable:    4000000 kB\nBuffers:          100000 kB\n";

    #[test]
    fn meminfo_pairs_total_with_available_in_bytes() {
        assert_eq!(
            parse_meminfo(MEMINFO),
            Some((8_000_000 * KIB, 4_000_000 * KIB))
        );
        // Kernels without MemAvailable leave the pair unknown rather than
        // guessing from MemFree.
        assert_eq!(parse_meminfo("MemTotal: 100 kB\n"), None);
        assert_eq!(parse_meminfo(""), None);
        assert_eq!(
            parse_meminfo("MemTotal: many kB\nMemAvailable: 1 kB\n"),
            None
        );
    }

    #[test]
    fn cgroup_limits_drop_unlimited_and_empty_values() {
        assert_eq!(cgroup_v2_limit("1073741824\n"), Some(1_073_741_824));
        assert_eq!(cgroup_v2_limit("max\n"), None);
        assert_eq!(cgroup_v2_limit("0\n"), None);
        assert_eq!(cgroup_v2_limit("-1\n"), None);
        assert_eq!(cgroup_v1_limit("2147483648\n"), Some(2_147_483_648));
        assert_eq!(cgroup_v1_limit(&V1_UNLIMITED.to_string()), None);
        assert_eq!(cgroup_v1_limit("9223372036854771712"), None);
        assert_eq!(cgroup_v1_limit("0"), None);
    }

    #[test]
    fn remaining_saturates_and_combine_prefers_the_cgroup_limit() {
        assert_eq!(remaining(100, 40), 60);
        assert_eq!(remaining(100, 250), 0);
        let host = Some((8000, 5000));
        assert_eq!(combine(Some((1000, 900)), host), Some((1000, 900)));
        // Host pressure bounds what the cgroup may still claim.
        assert_eq!(
            combine(Some((1000, 900)), Some((8000, 300))),
            Some((1000, 300))
        );
        // Usage lag can report more room than the limit; never above capacity.
        assert_eq!(
            combine(Some((1000, 1500)), Some((8000, 5000))),
            Some((1000, 1000))
        );
        assert_eq!(combine(Some((1000, 900)), None), Some((1000, 900)));
        assert_eq!(combine(None, host), Some((8000, 5000)));
        assert_eq!(combine(None, None), None);
    }

    #[test]
    fn probe_reports_a_usable_pair_on_procfs_hosts() {
        // Hosts without procfs have nothing to read; the assertion only
        // applies where the source exists.
        let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
            return;
        };
        let (_, host_available) = parse_meminfo(&text).unwrap();
        let Some((capacity, available)) = probe() else {
            panic!("procfs host without a usable memory pair");
        };
        // The cgroup limit may exceed host MemTotal (swap accounting), but
        // availability is always bounded by host MemAvailable.
        assert!(capacity > 0 && available <= capacity && available <= host_available);
    }
}

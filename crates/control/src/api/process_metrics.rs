//! Process-level resource series for the Server itself.
//!
//! Linux publishes both counters in `/proc/self`: `statm` counts resident
//! pages and `stat` reports consumed CPU in clock ticks. Reading is gated on
//! Linux and every parse is total, so an unreadable or malformed sample
//! yields `None` and the scrape simply omits the series instead of failing.

/// Resident set size of this process, in bytes.
pub const RESIDENT_MEMORY: &str = "process_resident_memory_bytes";
/// User + system CPU consumed by this process since start, in seconds.
pub const CPU_SECONDS: &str = "process_cpu_seconds_total";

/// One `/proc/self` sample of this process.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub resident_memory_bytes: u64,
    pub cpu_seconds_total: f64,
}

/// Resident bytes from a `/proc/self/statm` sample: the second field counts
/// pages, so the page size is supplied by the caller instead of assumed.
pub(crate) fn resident_bytes(statm: &str, page_size: u64) -> Option<u64> {
    let pages = statm.split_whitespace().nth(1)?.parse::<u64>().ok()?;
    pages.checked_mul(page_size)
}

/// Consumed CPU seconds from a `/proc/self/stat` sample: `utime + stime`, the
/// 14th and 15th fields, counted in clock ticks. The comm field may contain
/// spaces and parentheses, so field numbering restarts after the last `)`.
pub(crate) fn cpu_seconds(stat: &str, ticks_per_second: u64) -> Option<f64> {
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_whitespace().skip(11);
    let utime = fields.next()?.parse::<u64>().ok()?;
    let stime = fields.next()?.parse::<u64>().ok()?;
    let ticks = utime.checked_add(stime)?;
    Some(ticks as f64 / ticks_per_second.max(1) as f64)
}

/// Page size for the `statm` counter.
#[cfg(unix)]
fn page_size() -> u64 {
    // SAFETY: `sysconf` reads a kernel constant and does not touch memory.
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64
}

/// Clock ticks per second for the `stat` counters.
#[cfg(unix)]
fn ticks_per_second() -> u64 {
    // SAFETY: `sysconf` reads a kernel constant and does not touch memory.
    unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64
}

#[cfg(not(unix))]
fn page_size() -> u64 {
    4096
}

#[cfg(not(unix))]
fn ticks_per_second() -> u64 {
    100
}

/// Read one sample from `/proc/self`. Returns `None` off Linux and whenever
/// either file is unreadable, so a scrape never fails on a missing counter.
pub(crate) async fn sample() -> Option<Sample> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let statm = tokio::fs::read_to_string("/proc/self/statm").await.ok()?;
    let stat = tokio::fs::read_to_string("/proc/self/stat").await.ok()?;
    Some(Sample {
        resident_memory_bytes: resident_bytes(&statm, page_size())?,
        cpu_seconds_total: cpu_seconds(&stat, ticks_per_second())?,
    })
}

/// Render both series in the Prometheus text format, without labels.
pub(crate) fn render(sample: &Sample) -> String {
    format!(
        "# TYPE {RESIDENT_MEMORY} gauge\n{RESIDENT_MEMORY} {}\n\
         # TYPE {CPU_SECONDS} counter\n{CPU_SECONDS} {}\n",
        sample.resident_memory_bytes, sample.cpu_seconds_total
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resident_bytes_reads_the_second_statm_field_in_pages() {
        assert_eq!(
            resident_bytes("1048576 5678 910 0 0 0 0", 4096),
            Some(5678 * 4096)
        );
        // A non-4096 page size must scale the same page count.
        assert_eq!(resident_bytes("1048576 10 0 0 0 0 0", 16384), Some(163_840));
    }

    #[test]
    fn resident_bytes_rejects_truncated_or_overflowing_samples() {
        assert_eq!(resident_bytes("", 4096), None);
        assert_eq!(resident_bytes("1048576\n", 4096), None);
        assert_eq!(resident_bytes("1048576 x 0 0 0 0 0", 4096), None);
        assert_eq!(
            resident_bytes("1 18446744073709551615 0 0 0 0 0", 4096),
            None,
            "page count * page size must not overflow silently"
        );
    }

    #[test]
    fn cpu_seconds_sums_utime_and_stime_after_a_parenthesised_comm() {
        let stat = "4242 (control plane (v2)) S 1 2 3 4 5 6 7 8 9 10 250 150 0 0 0 0";
        assert_eq!(cpu_seconds(stat, 100), Some(4.0));
        assert_eq!(cpu_seconds(stat, 250), Some(1.6));
        // A zero tick rate would divide by zero; it is clamped instead.
        assert_eq!(
            cpu_seconds("4242 (x) S 0 0 0 0 0 0 0 0 0 0 100 50", 0),
            Some(150.0)
        );
    }

    #[test]
    fn cpu_seconds_rejects_a_truncated_stat_line() {
        // No comm field at all, and a line that stops before `stime`.
        assert_eq!(cpu_seconds("4242 S 1 2 3", 100), None);
        assert_eq!(
            cpu_seconds("4242 (x) S 1 2 3 4 5 6 7 8 9 10 250", 100),
            None
        );
        assert_eq!(cpu_seconds("4242 (x) S 0 0 0 0 0 0 0 0 0 0 x 1", 100), None);
    }

    #[test]
    fn render_emits_both_series_without_labels() {
        let body = render(&Sample {
            resident_memory_bytes: 23_615_488,
            cpu_seconds_total: 3.25,
        });
        assert_eq!(
            body,
            "# TYPE process_resident_memory_bytes gauge\n\
             process_resident_memory_bytes 23615488\n\
             # TYPE process_cpu_seconds_total counter\n\
             process_cpu_seconds_total 3.25\n"
        );
        assert!(!body.contains('='), "series must stay low-cardinality");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn sample_reads_this_process_and_cpu_never_decreases() {
        let first = sample().await.expect("Linux exposes /proc/self counters");
        assert!(first.resident_memory_bytes > 0);
        let busy = std::thread::spawn(|| (0..2_000_000u64).sum::<u64>());
        busy.join().unwrap();
        let second = sample().await.unwrap();
        assert!(second.resident_memory_bytes > 0);
        assert!(
            second.cpu_seconds_total >= first.cpu_seconds_total,
            "consumed CPU is monotonic: {} then {}",
            first.cpu_seconds_total,
            second.cpu_seconds_total
        );
    }
}

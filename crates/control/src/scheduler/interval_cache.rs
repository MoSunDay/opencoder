//! Non-blocking, mtime-cached loader for the scheduler's `scan_interval_secs`
//! ops knob. Avoids synchronous disk reads on Tokio worker threads and skips
//! JSON re-parsing when no candidate `schedules.json` file changed.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

#[derive(Debug, Clone)]
pub(super) struct IntervalCache {
    fingerprint: Option<Vec<FileStamp>>,
    cached_secs: u64,
    reloads: u64,
}

impl IntervalCache {
    pub(super) fn new(default_secs: u64) -> Self {
        Self {
            fingerprint: None,
            cached_secs: default_secs.max(1),
            reloads: 0,
        }
    }

    /// Synchronously inspect candidate `schedules.json` metadata and reload via
    /// `opencoder_core::config::load_schedules` only when the fingerprint
    /// changed. Intended to run on Tokio's blocking pool.
    pub(super) fn refresh_sync(&mut self, workdir: &Path, default_secs: u64) -> u64 {
        let fp = collect_fingerprint(workdir);
        if self.fingerprint.as_ref() == Some(&fp) {
            return self.cached_secs;
        }
        let next = opencoder_core::config::load_schedules(workdir)
            .scan_interval_secs
            .unwrap_or(default_secs)
            .max(1);
        self.fingerprint = Some(fp);
        self.cached_secs = next;
        self.reloads = self.reloads.saturating_add(1);
        next
    }
}

/// Fingerprint all candidate `schedules.json` locations that `load_schedules`
/// may consult (workdir project config, nearest git repo root, and global home).
fn collect_fingerprint(workdir: &Path) -> Vec<FileStamp> {
    let mut candidates = Vec::with_capacity(4);
    candidates.push(workdir.join(".opencoder").join("schedules.json"));
    if let Some(repo_root) = find_git_root(workdir) {
        let repo_cfg = repo_root.join(".opencoder").join("schedules.json");
        if !candidates.contains(&repo_cfg) {
            candidates.push(repo_cfg);
        }
    }
    if let Some(home) = dirs::home_dir() {
        let global_cfg = home.join(".opencoder").join("schedules.json");
        if !candidates.contains(&global_cfg) {
            candidates.push(global_cfg);
        }
    }
    candidates
        .into_iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            Some(FileStamp {
                path,
                modified: meta.modified().ok(),
                len: meta.len(),
            })
        })
        .collect()
}

fn find_git_root(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

/// Offload `IntervalCache::refresh_sync` onto Tokio's blocking pool so the
/// scheduler loop never performs synchronous filesystem I/O on async workers.
pub(super) async fn load_scan_interval_secs(
    workdir: PathBuf,
    mut cache: IntervalCache,
    default_secs: u64,
) -> (u64, IntervalCache) {
    let fallback = cache.cached_secs;
    match tokio::task::spawn_blocking(move || {
        let secs = cache.refresh_sync(&workdir, default_secs);
        (secs, cache)
    })
    .await
    {
        Ok(pair) => pair,
        Err(error) => {
            tracing::warn!(%error, "blocking schedule interval reload task failed");
            (fallback, IntervalCache::new(fallback))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn caches_when_unchanged_and_reloads_when_schedules_json_changes() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_dir = dir.path().join(".opencoder");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let cfg_file = cfg_dir.join("schedules.json");
        std::fs::write(&cfg_file, r#"{"scan_interval_secs": 7}"#).unwrap();

        let cache = IntervalCache::new(15);
        let (secs1, cache) = load_scan_interval_secs(dir.path().to_path_buf(), cache, 15).await;
        assert_eq!(secs1, 7);
        assert_eq!(cache.reloads, 1);

        // Second call with untouched file must hit cache without reparsing.
        let (secs2, cache) = load_scan_interval_secs(dir.path().to_path_buf(), cache, 15).await;
        assert_eq!(secs2, 7);
        assert_eq!(cache.reloads, 1);

        // Editing schedules.json updates len/mtime -> immediate hot reload.
        std::fs::write(&cfg_file, r#"{"scan_interval_secs": 23, "schedules": []}"#).unwrap();
        let (secs3, cache) = load_scan_interval_secs(dir.path().to_path_buf(), cache, 15).await;
        assert_eq!(secs3, 23);
        assert_eq!(cache.reloads, 2);
    }
}

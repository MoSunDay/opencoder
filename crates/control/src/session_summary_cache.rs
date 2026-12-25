//! Bounded LRU cache for control-plane session summaries (`GET /api/sessions`).
//!
//! - Terminal executions (`Done` / `Error` / `Cancelled`) are cached with a
//!   longer TTL (`300s`), automatically invalidated if the execution status
//!   changes (e.g., resumed) or an explicit mutation hits `/api/sessions/:id/*`.
//! - Active executions (`Pending` / `Running` / `Idle` / `Cancelling`) use a
//!   short TTL (`2s`) so rapid sidebar refreshes hit memory with 0 RPCs while
//!   live metadata updates remain fresh.
//! - Degraded/error summaries are never cached.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use opencoder_core::fleet::ExecutionStatus;
use serde_json::Value;

const DEFAULT_CAPACITY: usize = 2048;
const TERMINAL_TTL: Duration = Duration::from_secs(300);
const ACTIVE_TTL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionCacheStats {
    pub len: usize,
    pub hits: u64,
    pub misses: u64,
}

struct Entry {
    status: ExecutionStatus,
    summary: Value,
    cached_at: Instant,
    tick: u64,
}

struct Inner {
    capacity: usize,
    tick: u64,
    entries: HashMap<(String, String), Entry>,
    hits: u64,
    misses: u64,
}

pub struct SessionSummaryCache {
    inner: Mutex<Inner>,
}

impl Default for SessionSummaryCache {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl SessionSummaryCache {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        Self {
            inner: Mutex::new(Inner {
                capacity: cap,
                tick: 0,
                entries: HashMap::with_capacity(cap.min(512)),
                hits: 0,
                misses: 0,
            }),
        }
    }

    fn ttl_for(status: ExecutionStatus) -> Duration {
        match status {
            ExecutionStatus::Done
            | ExecutionStatus::Error
            | ExecutionStatus::Cancelled
            | ExecutionStatus::Interrupted => TERMINAL_TTL,
            ExecutionStatus::Pending
            | ExecutionStatus::Running
            | ExecutionStatus::Idle
            | ExecutionStatus::Cancelling => ACTIVE_TTL,
        }
    }

    /// Look up a cached summary if present, matching `status`, and within TTL.
    pub fn get(&self, node_id: &str, id: &str, status: ExecutionStatus) -> Option<Value> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let key = (node_id.to_owned(), id.to_owned());
        let now = Instant::now();
        let next_tick = guard.tick.wrapping_add(1);
        let expired = match guard.entries.get(&key) {
            Some(entry) => {
                entry.status != status
                    || now.duration_since(entry.cached_at) > Self::ttl_for(status)
            }
            None => {
                guard.misses += 1;
                return None;
            }
        };
        if expired {
            guard.entries.remove(&key);
            guard.misses += 1;
            return None;
        }
        guard.tick = next_tick;
        guard.hits += 1;
        let entry = guard.entries.get_mut(&key)?;
        entry.tick = next_tick;
        Some(entry.summary.clone())
    }

    /// Insert a valid (non-error) session summary into the bounded LRU cache.
    pub fn put(&self, node_id: &str, id: &str, status: ExecutionStatus, summary: Value) {
        if !summary.is_object() {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.tick = guard.tick.wrapping_add(1);
        let tick = guard.tick;
        let key = (node_id.to_owned(), id.to_owned());
        if !guard.entries.contains_key(&key) && guard.entries.len() >= guard.capacity {
            if let Some(victim) = guard
                .entries
                .iter()
                .min_by_key(|(_, e)| e.tick)
                .map(|(k, _)| k.clone())
            {
                guard.entries.remove(&victim);
            }
        }
        guard.entries.insert(
            key,
            Entry {
                status,
                summary,
                cached_at: Instant::now(),
                tick,
            },
        );
    }

    /// Invalidate all cached entries for execution `id` across any node.
    pub fn invalidate(&self, id: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.retain(|(_, exec_id), _| exec_id != id);
    }

    pub fn clear(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.clear();
    }

    pub fn stats(&self) -> SessionCacheStats {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        SessionCacheStats {
            len: guard.entries.len(),
            hits: guard.hits,
            misses: guard.misses,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cache_hits_invalidates_on_status_change_and_evicts_lru() {
        let cache = SessionSummaryCache::new(16);
        cache.put(
            "n1",
            "s1",
            ExecutionStatus::Done,
            json!({"id": "s1", "title": "A"}),
        );
        assert_eq!(
            cache.get("n1", "s1", ExecutionStatus::Done).unwrap()["title"],
            "A"
        );
        // Status change invalidates automatically.
        assert!(cache.get("n1", "s1", ExecutionStatus::Running).is_none());

        cache.put("n1", "s2", ExecutionStatus::Done, json!({"id": "s2"}));
        cache.invalidate("s2");
        assert!(cache.get("n1", "s2", ExecutionStatus::Done).is_none());

        for i in 0..24usize {
            cache.put(
                "n1",
                &format!("k-{i}"),
                ExecutionStatus::Done,
                json!({"id": i}),
            );
        }
        assert_eq!(cache.stats().len, 16);
    }
}

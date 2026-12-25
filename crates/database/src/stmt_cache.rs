//! Bounded per-connection LRU prepared statement cache.
//!
//! `turso::Connection::query` / `execute` re-lex, re-parse, and re-compile VDBE
//! bytecode on every invocation, while `turso::Connection::prepare_cached`
//! caches compiled programs in an unbounded connection-local map. This module
//! pairs `prepare_cached` (which preserves Turso's schema-cookie validation and
//! safe nested `Rows` execution) with a bounded LRU admission/eviction tracker:
//! static SQL templates hit the compiled program cache on every call, while
//! dynamic SQL churn marks the pooled connection for clean recycle once
//! evicted entries accumulate past capacity, keeping memory strictly bounded.

use std::collections::HashMap;
use turso::{Connection, IntoParams, Rows, Statement};

/// Default per-connection LRU capacity for cached prepared statements.
pub const DEFAULT_STMT_CACHE_CAPACITY: usize = 128;

const MIN_CAPACITY: usize = 16;
const MAX_CAPACITY: usize = 1024;

/// Resolve the per-connection LRU capacity from `OPENCODER_DB_STMT_CACHE_CAPACITY`
/// (clamped to `16..=1024`), falling back to [`DEFAULT_STMT_CACHE_CAPACITY`].
pub fn configured_capacity() -> usize {
    std::env::var("OPENCODER_DB_STMT_CACHE_CAPACITY")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map(|n| n.clamp(MIN_CAPACITY, MAX_CAPACITY))
        .unwrap_or(DEFAULT_STMT_CACHE_CAPACITY)
}

/// Snapshot of per-connection statement cache counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StmtCacheStats {
    pub len: usize,
    pub capacity: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// Bounded LRU tracker attached to each pooled database connection.
#[derive(Debug)]
pub struct PreparedStatementCache {
    capacity: usize,
    tick: u64,
    entries: HashMap<String, u64>,
    hits: u64,
    misses: u64,
    evictions: u64,
    unreclaimed_evictions: u64,
    cleared: bool,
}

impl PreparedStatementCache {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            tick: 0,
            entries: HashMap::with_capacity(cap.min(256)),
            hits: 0,
            misses: 0,
            evictions: 0,
            unreclaimed_evictions: 0,
            cleared: false,
        }
    }

    /// Record an access to `sql`, updating LRU recency and evicting the least
    /// recently used entry when at capacity. Returns `true` on cache hit.
    pub fn record_access(&mut self, sql: &str) -> bool {
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        if let Some(last_used) = self.entries.get_mut(sql) {
            *last_used = now;
            self.hits += 1;
            return true;
        }
        self.misses += 1;
        if self.entries.len() >= self.capacity {
            if let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, used)| **used)
                .map(|(key, _)| key.clone())
            {
                self.entries.remove(&victim);
                self.evictions += 1;
                self.unreclaimed_evictions += 1;
            }
        }
        self.entries.insert(sql.to_owned(), now);
        false
    }

    /// Clear tracked entries and flag the underlying connection for recycle on
    /// pool return so the driver's internal statement map is also reclaimed.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.cleared = true;
    }

    /// Whether the pool should drop and lazily recreate this connection on
    /// return instead of re-pooling it, bounding driver-side cache memory.
    pub fn needs_recycle(&self) -> bool {
        self.cleared || self.unreclaimed_evictions >= self.capacity as u64
    }

    pub fn stats(&self) -> StmtCacheStats {
        StmtCacheStats {
            len: self.entries.len(),
            capacity: self.capacity,
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
        }
    }
}

/// Prepare a cached statement on a raw [`Connection`] and execute it as a query.
pub async fn query_cached(
    conn: &Connection,
    sql: &str,
    params: impl IntoParams,
) -> turso::Result<Rows> {
    let mut stmt = conn.prepare_cached(sql).await?;
    stmt.query(params).await
}

/// Prepare a cached statement on a raw [`Connection`] and execute it as a mutation.
pub async fn execute_cached(
    conn: &Connection,
    sql: &str,
    params: impl IntoParams,
) -> turso::Result<u64> {
    let mut stmt = conn.prepare_cached(sql).await?;
    stmt.execute(params).await
}

/// Prepare a cached statement while tracking bounded LRU admission on `cache`.
pub(crate) async fn prepare_with_lru(
    conn: &Connection,
    cache: &std::sync::Mutex<PreparedStatementCache>,
    sql: &str,
) -> turso::Result<Statement> {
    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.record_access(sql);
    }
    conn.prepare_cached(sql).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_evicts_least_recently_used_and_flags_recycle_at_capacity() {
        let mut cache = PreparedStatementCache::new(3);
        assert!(!cache.record_access("SELECT 1"));
        assert!(!cache.record_access("SELECT 2"));
        assert!(!cache.record_access("SELECT 3"));
        // Touch SELECT 1 so SELECT 2 becomes least recently used.
        assert!(cache.record_access("SELECT 1"));
        assert!(!cache.record_access("SELECT 4"));
        assert!(cache.record_access("SELECT 1"));
        assert!(!cache.record_access("SELECT 2")); // was evicted

        let stats = cache.stats();
        assert_eq!(stats.len, 3);
        assert_eq!(stats.capacity, 3);
        assert_eq!(stats.hits, 2);
        assert_eq!(stats.misses, 5);
        assert_eq!(stats.evictions, 2);
        assert!(!cache.needs_recycle());

        // One more eviction reaches capacity (3) -> recycle flagged.
        assert!(!cache.record_access("SELECT 5"));
        assert!(cache.needs_recycle());
    }

    #[test]
    fn clear_empties_entries_and_requests_recycle() {
        let mut cache = PreparedStatementCache::new(4);
        cache.record_access("SELECT 1");
        assert!(!cache.needs_recycle());
        cache.clear();
        assert_eq!(cache.stats().len, 0);
        assert!(cache.needs_recycle());
    }
}

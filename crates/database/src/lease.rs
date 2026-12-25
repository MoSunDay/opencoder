//! Connection ownership shared with its originating pool.

use std::{
    fmt,
    ops::Deref,
    sync::{Arc, Mutex},
};
use turso::{Connection, IntoParams, Rows, Statement};

use crate::pool::Inner;
use crate::stmt_cache::{self, PreparedStatementCache, StmtCacheStats};

/// A connection that keeps its originating pool alive.
///
/// Every clone owns another pool reference, so a writer's shared maintenance
/// lease is released only after the final escaped connection clone is gone. Fields drop in
/// declaration order: the native connection closes before the pool reference.
#[derive(Clone)]
pub struct ConnectionLease {
    connection: Connection,
    stmt_cache: Arc<Mutex<PreparedStatementCache>>,
    #[allow(dead_code)]
    pool: Arc<Inner>,
}

impl ConnectionLease {
    pub(crate) fn new(
        pool: Arc<Inner>,
        connection: Connection,
        stmt_cache: Arc<Mutex<PreparedStatementCache>>,
    ) -> Self {
        Self {
            connection,
            stmt_cache,
            pool,
        }
    }

    /// Prepare `sql` through this connection's bounded LRU statement cache.
    pub async fn prepare_cached_lru(&self, sql: &str) -> turso::Result<Statement> {
        stmt_cache::prepare_with_lru(&self.connection, &self.stmt_cache, sql).await
    }

    /// Run a parameterized read query using this connection's bounded LRU statement cache.
    pub async fn query_cached(&self, sql: &str, params: impl IntoParams) -> turso::Result<Rows> {
        let mut stmt = self.prepare_cached_lru(sql).await?;
        stmt.query(params).await
    }

    /// Run a parameterized statement using this connection's bounded LRU statement cache.
    pub async fn execute_cached(&self, sql: &str, params: impl IntoParams) -> turso::Result<u64> {
        let mut stmt = self.prepare_cached_lru(sql).await?;
        stmt.execute(params).await
    }

    /// Clear this connection's prepared statement cache and mark it for recycle on pool return.
    pub fn clear_stmt_cache(&self) {
        self.stmt_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Inspect hit/miss/eviction counters for this connection's statement cache.
    pub fn stmt_cache_stats(&self) -> StmtCacheStats {
        self.stmt_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stats()
    }
}

impl Deref for ConnectionLease {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl fmt::Debug for ConnectionLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ConnectionLease").finish()
    }
}

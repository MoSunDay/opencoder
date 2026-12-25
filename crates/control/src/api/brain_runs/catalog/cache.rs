//! Revision-stamped in-process cache for read-heavy Brain capability projections.
//!
//! Eliminates repeated cross-DB capability + `capability_target` joins while
//! guaranteeing strict read-after-write linearizability via monotonic revision
//! guards and immediate mutation invalidation.

use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

pub type AgentCapabilityGroups = Vec<(String, Vec<Value>)>;

pub struct BrainCatalogCache {
    rev: AtomicU64,
    agent_groups: RwLock<Option<(u64, Arc<AgentCapabilityGroups>)>>,
}

impl Default for BrainCatalogCache {
    fn default() -> Self {
        Self::new()
    }
}

impl BrainCatalogCache {
    pub fn new() -> Self {
        Self {
            rev: AtomicU64::new(1),
            agent_groups: RwLock::new(None),
        }
    }

    pub fn revision(&self) -> u64 {
        self.rev.load(Ordering::Acquire)
    }

    /// Increment monotonic version and drop cached projections immediately.
    pub fn invalidate(&self) {
        self.rev.fetch_add(1, Ordering::AcqRel);
        let mut guard = self.agent_groups.write().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }

    pub fn get_agent_groups(&self) -> Option<Arc<AgentCapabilityGroups>> {
        let current = self.revision();
        let guard = self.agent_groups.read().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some((rev, val)) if *rev == current => Some(Arc::clone(val)),
            _ => None,
        }
    }

    /// Publish a freshly computed snapshot only if no write raced with its load.
    pub fn put_agent_groups(&self, observed_rev: u64, value: Arc<AgentCapabilityGroups>) {
        if self.revision() != observed_rev {
            return;
        }
        let mut guard = self.agent_groups.write().unwrap_or_else(|e| e.into_inner());
        if self.revision() == observed_rev {
            *guard = Some((observed_rev, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cache_hits_invalidates_and_rejects_stale_publish() {
        let cache = BrainCatalogCache::new();
        let r1 = cache.revision();
        assert!(cache.get_agent_groups().is_none());

        let snap = Arc::new(vec![("act".to_string(), vec![json!({"id": "c1"})])]);
        cache.put_agent_groups(r1, Arc::clone(&snap));
        assert_eq!(cache.get_agent_groups().as_deref(), Some(snap.as_ref()));

        cache.invalidate();
        assert!(cache.get_agent_groups().is_none());
        // Publishing under stale r1 after invalidation must be rejected.
        cache.put_agent_groups(r1, Arc::clone(&snap));
        assert!(cache.get_agent_groups().is_none());

        let r2 = cache.revision();
        assert!(r2 > r1);
        cache.put_agent_groups(r2, Arc::clone(&snap));
        assert_eq!(cache.get_agent_groups().as_deref(), Some(snap.as_ref()));
    }
}

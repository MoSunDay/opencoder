//! Revision-stamped, single-flight in-memory prebuilt adjacency graph cache
//! and RFC 9110 `ETag` / `If-None-Match` helper for `GET /envs/:env/graph`.

use crate::api::directories::{BELONGS_TO, DIRECTORY_TYPE, ROOT_DIRECTORY};
use crate::domain::{Entity, Relationship};
use axum::body::Bytes;
use axum::http::{header, HeaderMap};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, RwLock};
use uuid::Uuid;

/// Lightweight directory projection pre-indexed inside [`CachedEnvGraph`].
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct DirectoryItem {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub parent_id: Option<Uuid>,
    pub revision: i64,
    pub is_deleted: bool,
}

/// Pre-filtered, deduplicated, integer-indexed adjacency graph for one environment revision.
///
/// Using compact `usize` node/edge indices eliminates `Uuid` hashing and per-request
/// adjacency map construction, allowing center-anchored BFS to run in `O(|V_vis| + |E_vis|)`.
#[derive(Debug)]
pub(crate) struct CachedEnvGraph {
    pub rev: u64,
    pub entities: Arc<[Entity]>,
    pub entity_idx: HashMap<Uuid, usize>,
    pub relationships: Arc<[Relationship]>,
    /// `out_adj[src_idx]` contains `(edge_idx, dst_idx)` in original `relationships` order.
    pub out_adj: Vec<Vec<(usize, usize)>>,
    /// `in_adj[dst_idx]` contains `(edge_idx, src_idx)` in original `relationships` order.
    pub in_adj: Vec<Vec<(usize, usize)>>,
    /// Pre-serialized `{"items": ..., "root_id": ...}` JSON bytes for zero-copy `200 OK` responses.
    pub directories_json: Bytes,
}

impl CachedEnvGraph {
    pub(crate) fn build(
        rev: u64,
        raw_entities: Vec<Entity>,
        raw_relationships: Vec<Relationship>,
    ) -> Self {
        let mut entities = Vec::with_capacity(raw_entities.len());
        let mut entity_idx = HashMap::with_capacity(raw_entities.len());
        for node in raw_entities {
            if node.is_deleted || entity_idx.contains_key(&node.id) {
                continue;
            }
            let idx = entities.len();
            entity_idx.insert(node.id, idx);
            entities.push(node);
        }

        let mut relationships = Vec::with_capacity(raw_relationships.len());
        let mut seen_edges = HashSet::with_capacity(raw_relationships.len());
        let mut out_adj = vec![Vec::new(); entities.len()];
        let mut in_adj = vec![Vec::new(); entities.len()];
        let mut dir_parents: HashMap<Uuid, Uuid> = HashMap::new();
        for edge in raw_relationships {
            if edge.is_deleted {
                continue;
            }
            if edge.relationship_type_id == BELONGS_TO {
                dir_parents.insert(edge.source_entity_id, edge.target_entity_id);
            }
            if !seen_edges.insert(edge.id) {
                continue;
            }
            let (Some(&src), Some(&dst)) = (
                entity_idx.get(&edge.source_entity_id),
                entity_idx.get(&edge.target_entity_id),
            ) else {
                continue;
            };
            let e_idx = relationships.len();
            out_adj[src].push((e_idx, dst));
            in_adj[dst].push((e_idx, src));
            relationships.push(edge);
        }

        let directories: Vec<DirectoryItem> = entities
            .iter()
            .filter(|e| e.entity_type_id == DIRECTORY_TYPE)
            .map(|e| DirectoryItem {
                id: e.id,
                name: e.name.clone(),
                description: e.description.clone(),
                parent_id: dir_parents.get(&e.id).copied(),
                revision: e.revision,
                is_deleted: e.is_deleted,
            })
            .collect();
        let directories_json = Bytes::from(
            serde_json::to_vec(&serde_json::json!({
                "items": &directories,
                "root_id": ROOT_DIRECTORY,
            }))
            .unwrap_or_else(|_| br#"{"items":[],"root_id":null}"#.to_vec()),
        );

        Self {
            rev,
            entities: Arc::from(entities),
            entity_idx,
            relationships: Arc::from(relationships),
            out_adj,
            in_adj,
            directories_json,
        }
    }
}

#[derive(Default)]
struct EnvSlot {
    singleflight: Arc<tokio::sync::Mutex<()>>,
    entry: RwLock<Option<Arc<CachedEnvGraph>>>,
}

#[derive(Default)]
pub(crate) struct GraphSnapshotCache {
    envs: RwLock<HashMap<i64, Arc<EnvSlot>>>,
}

impl GraphSnapshotCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn slot_for(&self, env_num: i64) -> Arc<EnvSlot> {
        if let Some(slot) = self
            .envs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&env_num)
        {
            return Arc::clone(slot);
        }
        let mut map = self.envs.write().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(env_num)
                .or_insert_with(|| Arc::new(EnvSlot::default())),
        )
    }

    fn read_hit(slot: &EnvSlot, rev: u64) -> Option<Arc<CachedEnvGraph>> {
        let guard = slot.entry.read().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().and_then(|cached| {
            if cached.rev == rev {
                Some(Arc::clone(cached))
            } else {
                None
            }
        })
    }

    /// Return the cached prebuilt graph for `(env_num, current_rev())` or load & build it
    /// once under a per-environment single-flight lock.
    pub(crate) async fn get_or_load<F, Fut, E>(
        &self,
        env_num: i64,
        current_rev: impl Fn() -> u64,
        loader: F,
    ) -> Result<Arc<CachedEnvGraph>, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(Vec<Entity>, Vec<Relationship>), E>>,
    {
        let slot = self.slot_for(env_num);
        let rev = current_rev();
        if let Some(hit) = Self::read_hit(&slot, rev) {
            return Ok(hit);
        }
        let _guard = slot.singleflight.lock().await;
        let started_rev = current_rev();
        if let Some(hit) = Self::read_hit(&slot, started_rev) {
            return Ok(hit);
        }
        let (nodes, edges) = loader().await?;
        let built = Arc::new(CachedEnvGraph::build(started_rev, nodes, edges));
        if current_rev() == started_rev {
            *slot.entry.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&built));
        }
        Ok(built)
    }
}

/// Derive a strong RFC 9110 ETag from `(env_num, graph_rev, canonical_query_hash)`.
pub(crate) fn format_etag(env_num: i64, rev: u64, query_hash: u64) -> String {
    format!(r#""og-{env_num}-{rev}-{query_hash:016x}""#)
}

/// Derive a strong RFC 9110 ETag for `GET /envs/:env/directories/tree`.
pub(crate) fn format_dir_etag(env_num: i64, rev: u64, include_deleted: bool) -> String {
    format!(r#""od-{env_num}-{rev}-{}""#, u8::from(include_deleted))
}

/// Derive a strong RFC 9110 ETag for `GET /envs/:env/entities/:id`.
pub(crate) fn format_entity_detail_etag(env_num: i64, id: Uuid, rev: u64) -> String {
    format!(r#""oe-{env_num}-{id}-{rev}""#)
}

/// RFC 9110 `If-None-Match` weak comparison supporting wildcard `*`, weak tags `W/"..."`,
/// and comma-separated lists.
pub(crate) fn etag_matches(headers: &HeaderMap, expected: &str) -> bool {
    fn strip_weak(raw: &str) -> &str {
        let s = raw.trim();
        s.strip_prefix("W/").unwrap_or(s).trim()
    }
    let target = strip_weak(expected);
    for value in headers.get_all(header::IF_NONE_MATCH) {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for part in text.split(',') {
            let token = part.trim();
            if token == "*" || strip_weak(token) == target {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn etag_matching_handles_strong_weak_lists_and_wildcard() {
        let expected = format_etag(1, 5, 0xdeadbeef);
        let mut h = HeaderMap::new();
        assert!(!etag_matches(&h, &expected));

        h.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&expected).unwrap(),
        );
        assert!(etag_matches(&h, &expected));

        h.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&format!("W/{expected}")).unwrap(),
        );
        assert!(etag_matches(&h, &expected));

        h.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&format!(r#""other", {expected}"#)).unwrap(),
        );
        assert!(etag_matches(&h, &expected));

        h.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(etag_matches(&h, &expected));
    }

    #[tokio::test]
    async fn single_flight_coalesces_concurrent_misses_and_reloads_on_rev_bump() {
        let cache = Arc::new(GraphSnapshotCache::new());
        let rev = Arc::new(AtomicU64::new(1));
        let loads = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..12 {
            let cache = Arc::clone(&cache);
            let rev = Arc::clone(&rev);
            let loads = Arc::clone(&loads);
            handles.push(tokio::spawn(async move {
                cache
                    .get_or_load(
                        1,
                        || rev.load(Ordering::SeqCst),
                        || {
                            let loads = Arc::clone(&loads);
                            async move {
                                loads.fetch_add(1, Ordering::SeqCst);
                                tokio::time::sleep(Duration::from_millis(20)).await;
                                Ok::<_, ()>((vec![], vec![]))
                            }
                        },
                    )
                    .await
                    .unwrap()
            }));
        }
        for h in handles {
            assert_eq!(h.await.unwrap().rev, 1);
        }
        assert_eq!(loads.load(Ordering::SeqCst), 1);

        rev.fetch_add(1, Ordering::SeqCst);
        let loads2 = Arc::clone(&loads);
        let next = cache
            .get_or_load(
                1,
                || rev.load(Ordering::SeqCst),
                || async move {
                    loads2.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, ()>((vec![], vec![]))
                },
            )
            .await
            .unwrap();
        assert_eq!(next.rev, 2);
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }
}

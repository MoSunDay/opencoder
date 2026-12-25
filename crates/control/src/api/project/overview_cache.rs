//! Revision-stamped, single-flight snapshot cache + HTTP `ETag`/`304`
//! negotiation for `GET /api/project/overview` (`full` & `summary` views).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method};
use axum::middleware::Next;
use axum::response::Response;
use opencoder_store::project::overview::{load_with_records, OverviewViewMode};

use super::ontology_changes::attach_overview_summaries_with_records;
use crate::AppState;

/// Pre-serialized overview snapshot with strong ETag derived from monotonic
/// `(project_rev, ontology_rev, view)` coordinates.
#[derive(Debug, Clone)]
pub struct CachedOverview {
    pub project_rev: u64,
    pub ontology_rev: u64,
    pub etag: String,
    pub bytes: Bytes,
    gzip: Arc<OnceLock<Bytes>>,
    brotli: Arc<OnceLock<Bytes>>,
}

impl CachedOverview {
    /// Return a zero-copy `Bytes` payload for the negotiated encoding,
    /// compressing at most once per snapshot revision.
    pub fn payload_for(&self, enc: crate::http_perf::StaticEncoding) -> Bytes {
        match enc {
            crate::http_perf::StaticEncoding::Brotli => self
                .brotli
                .get_or_init(|| crate::http_perf::fast_brotli(&self.bytes))
                .clone(),
            crate::http_perf::StaticEncoding::Gzip => self
                .gzip
                .get_or_init(|| crate::http_perf::fast_gzip(&self.bytes))
                .clone(),
            crate::http_perf::StaticEncoding::Identity => self.bytes.clone(),
        }
    }
}

#[derive(Default)]
struct CacheSlot {
    singleflight: tokio::sync::Mutex<()>,
    entry: RwLock<Option<CachedOverview>>,
}

/// Process-wide cache for `/api/project/overview`.
///
/// Linearizable read-after-write guarantee:
/// - Mutating requests call `bump_project_rev()` / `bump_ontology_rev()` after
///   the write completes and before the HTTP response returns.
/// - Cold loads capture `started_rev` before querying Turso and only publish
///   into the cache slot if `current_revs() == started_rev`, preventing an
///   in-flight stale read from poisoning a newer revision.
pub struct ProjectOverviewCache {
    project_rev: AtomicU64,
    ontology_rev: AtomicU64,
    full: CacheSlot,
    summary: CacheSlot,
}

impl Default for ProjectOverviewCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectOverviewCache {
    pub fn new() -> Self {
        Self {
            project_rev: AtomicU64::new(1),
            ontology_rev: AtomicU64::new(1),
            full: CacheSlot::default(),
            summary: CacheSlot::default(),
        }
    }

    pub fn current_revs(&self) -> (u64, u64) {
        (
            self.project_rev.load(Ordering::SeqCst),
            self.ontology_rev.load(Ordering::SeqCst),
        )
    }

    pub fn bump_project_rev(&self) -> u64 {
        self.project_rev.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn bump_ontology_rev(&self) -> u64 {
        self.ontology_rev.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn slot(&self, mode: OverviewViewMode) -> &CacheSlot {
        match mode {
            OverviewViewMode::Full => &self.full,
            OverviewViewMode::Summary => &self.summary,
        }
    }

    fn read_cached(&self, mode: OverviewViewMode, revs: (u64, u64)) -> Option<CachedOverview> {
        let guard = self
            .slot(mode)
            .entry
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .filter(|snap| snap.project_rev == revs.0 && snap.ontology_rev == revs.1)
            .cloned()
    }

    pub async fn get_or_load(
        &self,
        state: &AppState,
        mode: OverviewViewMode,
    ) -> anyhow::Result<CachedOverview> {
        let revs = self.current_revs();
        if let Some(hit) = self.read_cached(mode, revs) {
            return Ok(hit);
        }

        // Single-flight coalescing per view mode prevents cold-cache stampedes.
        let _flight = self.slot(mode).singleflight.lock().await;
        let started_rev = self.current_revs();
        if let Some(hit) = self.read_cached(mode, started_rev) {
            return Ok(hit);
        }

        let mut loaded = load_with_records(state.projects.as_ref(), mode).await?;
        attach_overview_summaries_with_records(
            state,
            &mut loaded.overview,
            &loaded.goals,
            &loaded.initiatives,
        )
        .await;
        let raw = serde_json::to_vec(&loaded.overview)?;
        let view_label = match mode {
            OverviewViewMode::Full => "full",
            OverviewViewMode::Summary => "summary",
        };
        let snap = CachedOverview {
            project_rev: started_rev.0,
            ontology_rev: started_rev.1,
            etag: format!("\"ov-{}-{}-{view_label}\"", started_rev.0, started_rev.1),
            bytes: Bytes::from(raw),
            gzip: Arc::new(OnceLock::new()),
            brotli: Arc::new(OnceLock::new()),
        };

        // Only populate cache if no concurrent mutation advanced the revision
        // while the DB load was in flight.
        if self.current_revs() == started_rev {
            let mut guard = self
                .slot(mode)
                .entry
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(snap.clone());
        }
        Ok(snap)
    }
}

/// RFC 9110 `If-None-Match` matcher supporting `*`, strong `"..."`, weak
/// `W/"..."`, and comma-separated lists of entity-tags.
pub fn etag_matches(headers: &HeaderMap, expected_etag: &str) -> bool {
    let expected_opaque = strip_weak(expected_etag.trim());
    for header_val in headers.get_all(axum::http::header::IF_NONE_MATCH) {
        let Ok(text) = header_val.to_str() else {
            continue;
        };
        for raw in text.split(',') {
            let candidate = raw.trim();
            if candidate == "*" || strip_weak(candidate) == expected_opaque {
                return true;
            }
        }
    }
    false
}

fn strip_weak(tag: &str) -> &str {
    tag.strip_prefix("W/")
        .or_else(|| tag.strip_prefix("w/"))
        .unwrap_or(tag)
}

/// Axum middleware that invalidates [`ProjectOverviewCache`] immediately after
/// any mutating HTTP request against `/api/project*`, `/api/executions*`, or
/// `/api/ontology*` completes, guaranteeing strict read-after-write consistency.
pub(crate) async fn invalidate_on_mutation(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let is_mutating = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    let path = if is_mutating {
        req.uri().path().to_owned()
    } else {
        String::new()
    };

    let response = next.run(req).await;

    if is_mutating {
        if path.starts_with("/api/project") || path.starts_with("/api/executions") {
            state.overview_cache.bump_project_rev();
        }
        if path.starts_with("/api/ontology") {
            state.overview_cache.bump_ontology_rev();
        }
        if path.starts_with("/api/brain") {
            state.brain_catalog_cache.invalidate();
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn etag_matches_handles_strong_weak_list_and_wildcard() {
        let expected = "\"ov-7-3-summary\"";
        let mut h = HeaderMap::new();
        assert!(!etag_matches(&h, expected));

        h.insert(
            "if-none-match",
            HeaderValue::from_static("\"ov-7-3-summary\""),
        );
        assert!(etag_matches(&h, expected));

        h.insert(
            "if-none-match",
            HeaderValue::from_static("W/\"ov-7-3-summary\""),
        );
        assert!(etag_matches(&h, expected));

        h.insert(
            "if-none-match",
            HeaderValue::from_static("\"ov-1-1-summary\", \"ov-7-3-summary\""),
        );
        assert!(etag_matches(&h, expected));

        h.insert("if-none-match", HeaderValue::from_static("*"));
        assert!(etag_matches(&h, expected));

        h.insert(
            "if-none-match",
            HeaderValue::from_static("\"ov-6-3-summary\""),
        );
        assert!(!etag_matches(&h, expected));
    }
}

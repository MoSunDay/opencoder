//! Revision-stamped, single-flight cache for per-env `Arc<OntologyInspectSnapshot>`
//! and lightweight Project/Initiative metadata used by Ontology conflict APIs.

use crate::AppState;
use futures::future::try_join_all;
use opencoder_ontology::{AppError as OntologyError, OntologyInspectSnapshot};
use opencoder_store::{ProjectGoalRecord, ProjectInitiativeRecord};
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::{Arc, RwLock};

#[derive(Clone)]
enum CachedEnv {
    Present(Arc<OntologyInspectSnapshot>),
    NotFound,
}

#[derive(Default)]
struct EnvSlot {
    singleflight: Arc<tokio::sync::Mutex<()>>,
    entry: RwLock<Option<(u64, CachedEnv)>>,
}

pub type ProjectScopes = (
    Arc<Vec<ProjectGoalRecord>>,
    Arc<Vec<ProjectInitiativeRecord>>,
);

#[derive(Clone)]
struct CachedProjectScopes {
    project_rev: u64,
    goals: Arc<Vec<ProjectGoalRecord>>,
    initiatives: Arc<Vec<ProjectInitiativeRecord>>,
}

#[derive(Default)]
struct ScopeSlot {
    singleflight: tokio::sync::Mutex<()>,
    entry: RwLock<Option<CachedProjectScopes>>,
}

/// Process-wide cache for Ontology inspect snapshots (keyed by `env_key` + `ontology_rev`)
/// and lightweight Project/Initiative scope headers (keyed by `project_rev`).
///
/// Linearizable read-after-write guarantee:
/// - Any mutating `/api/ontology*` or `/api/project*` request bumps the corresponding
///   monotonic revision in `ProjectOverviewCache` before returning HTTP response.
/// - Cold loads capture `started_rev` before reading storage and publish only when
///   `current_rev() == started_rev`, preventing an in-flight stale read from poisoning
///   a newer revision.
#[derive(Default)]
pub struct OntologySnapshotCache {
    envs: RwLock<HashMap<String, Arc<EnvSlot>>>,
    project_scopes: ScopeSlot,
}

impl OntologySnapshotCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn slot_for(&self, env_key: &str) -> Arc<EnvSlot> {
        if let Some(slot) = self
            .envs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(env_key)
        {
            return Arc::clone(slot);
        }
        let mut map = self.envs.write().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(env_key.to_owned())
                .or_insert_with(|| Arc::new(EnvSlot::default())),
        )
    }

    /// Load a single environment snapshot using revision-stamped caching + single-flight.
    pub async fn get_or_load_env_with<F, Fut>(
        &self,
        env_key: &str,
        current_rev: impl Fn() -> u64,
        loader: F,
    ) -> Result<Option<Arc<OntologyInspectSnapshot>>, String>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<Option<OntologyInspectSnapshot>, String>>,
    {
        let slot = self.slot_for(env_key);
        let rev = current_rev();
        if let Some(hit) = Self::read_hit(&slot, rev) {
            return Ok(hit);
        }
        let _guard = slot.singleflight.lock().await;
        let started_rev = current_rev();
        if let Some(hit) = Self::read_hit(&slot, started_rev) {
            return Ok(hit);
        }
        let loaded = loader(env_key.to_owned()).await?;
        let cached = match loaded {
            Some(snap) => CachedEnv::Present(Arc::new(snap)),
            None => CachedEnv::NotFound,
        };
        if current_rev() == started_rev {
            *slot.entry.write().unwrap_or_else(|e| e.into_inner()) =
                Some((started_rev, cached.clone()));
        }
        Ok(match cached {
            CachedEnv::Present(snap) => Some(snap),
            CachedEnv::NotFound => None,
        })
    }

    fn read_hit(slot: &EnvSlot, rev: u64) -> Option<Option<Arc<OntologyInspectSnapshot>>> {
        let guard = slot.entry.read().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().and_then(|(cached_rev, entry)| {
            if *cached_rev != rev {
                return None;
            }
            Some(match entry {
                CachedEnv::Present(snap) => Some(Arc::clone(snap)),
                CachedEnv::NotFound => None,
            })
        })
    }

    /// Concurrently load all deduplicated `env_keys`, coalescing concurrent misses per env.
    pub async fn load_many_with<F, Fut>(
        &self,
        env_keys: BTreeSet<String>,
        current_rev: impl Fn() -> u64 + Copy,
        loader: F,
    ) -> Result<HashMap<String, Arc<OntologyInspectSnapshot>>, String>
    where
        F: Fn(String) -> Fut + Copy,
        Fut: Future<Output = Result<Option<OntologyInspectSnapshot>, String>>,
    {
        if env_keys.is_empty() {
            return Ok(HashMap::new());
        }
        let futs = env_keys.into_iter().map(|env_key| async move {
            let snap = self
                .get_or_load_env_with(&env_key, current_rev, loader)
                .await?;
            Ok::<(String, Option<Arc<OntologyInspectSnapshot>>), String>((env_key, snap))
        });
        let pairs = try_join_all(futs).await?;
        let mut out = HashMap::with_capacity(pairs.len());
        for (env_key, snap) in pairs {
            if let Some(snap) = snap {
                out.insert(env_key, snap);
            }
        }
        Ok(out)
    }

    /// Production helper: load snapshots from `state.ontology` stamped with `overview_cache`'s
    /// `ontology_rev`.
    pub async fn load_for_state(
        &self,
        state: &AppState,
        env_keys: BTreeSet<String>,
    ) -> Result<(HashMap<String, Arc<OntologyInspectSnapshot>>, bool), String> {
        let Some(ontology) = state.ontology.as_ref() else {
            return Ok((HashMap::new(), false));
        };
        let rev_fn = || state.overview_cache.current_revs().1;
        let map = self
            .load_many_with(env_keys, rev_fn, |env_key| async move {
                match ontology.inspect_snapshot(&env_key).await {
                    Ok(snap) => Ok(Some(snap)),
                    Err(OntologyError::NotFound) => Ok(None),
                    Err(err) => Err(err.to_string()),
                }
            })
            .await?;
        Ok((map, true))
    }

    /// Load lightweight Goals + Initiatives (with `detail_md` stripped to save RAM) cached by
    /// `project_rev` with single-flight coalescing.
    pub async fn load_project_scopes(&self, state: &AppState) -> Result<ProjectScopes, String> {
        let rev = state.overview_cache.current_revs().0;
        if let Some(hit) = self.read_scopes_hit(rev) {
            return Ok(hit);
        }
        let _guard = self.project_scopes.singleflight.lock().await;
        let started_rev = state.overview_cache.current_revs().0;
        if let Some(hit) = self.read_scopes_hit(started_rev) {
            return Ok(hit);
        }
        let (mut goals, mut initiatives) = tokio::try_join!(
            state.projects.list_goals(),
            state.projects.list_initiatives(None),
        )
        .map_err(|err| err.to_string())?;
        // Conflict analysis only reads id/title/status/goal_id; strip large Markdown payloads.
        for g in &mut goals {
            g.detail_md = None;
        }
        for i in &mut initiatives {
            i.detail_md = None;
        }
        let goals = Arc::new(goals);
        let initiatives = Arc::new(initiatives);
        if state.overview_cache.current_revs().0 == started_rev {
            *self
                .project_scopes
                .entry
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(CachedProjectScopes {
                project_rev: started_rev,
                goals: Arc::clone(&goals),
                initiatives: Arc::clone(&initiatives),
            });
        }
        Ok((goals, initiatives))
    }

    fn read_scopes_hit(&self, rev: u64) -> Option<ProjectScopes> {
        let guard = self
            .project_scopes
            .entry
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard.as_ref().and_then(|cached| {
            if cached.project_rev != rev {
                return None;
            }
            Some((Arc::clone(&cached.goals), Arc::clone(&cached.initiatives)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn fake_snap(env: &str, env_num: i64) -> OntologyInspectSnapshot {
        OntologyInspectSnapshot {
            env_key: env.into(),
            env_num,
            entity_types: vec![],
            relationship_types: vec![],
            entities: vec![],
            relationships: vec![],
        }
    }

    #[tokio::test]
    async fn single_flight_coalesces_concurrent_misses_and_invalidates_on_rev_bump() {
        let cache = Arc::new(OntologySnapshotCache::new());
        let rev = Arc::new(AtomicU64::new(1));
        let loads = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..16 {
            let cache = Arc::clone(&cache);
            let rev = Arc::clone(&rev);
            let loads = Arc::clone(&loads);
            handles.push(tokio::spawn(async move {
                cache
                    .get_or_load_env_with(
                        "prod",
                        || rev.load(Ordering::SeqCst),
                        |env| {
                            let loads = Arc::clone(&loads);
                            async move {
                                loads.fetch_add(1, Ordering::SeqCst);
                                tokio::time::sleep(Duration::from_millis(25)).await;
                                Ok(Some(fake_snap(&env, 1)))
                            }
                        },
                    )
                    .await
                    .unwrap()
                    .unwrap()
            }));
        }
        for h in handles {
            assert_eq!(h.await.unwrap().env_num, 1);
        }
        assert_eq!(
            loads.load(Ordering::SeqCst),
            1,
            "expected single-flight 1 load"
        );

        // Bump ontology revision -> immediately misses and reloads fresh snapshot
        rev.fetch_add(1, Ordering::SeqCst);
        let loads2 = Arc::clone(&loads);
        let fresh = cache
            .get_or_load_env_with(
                "prod",
                || rev.load(Ordering::SeqCst),
                |env| async move {
                    loads2.fetch_add(1, Ordering::SeqCst);
                    Ok(Some(fake_snap(&env, 2)))
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(fresh.env_num, 2);
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn load_many_fetches_distinct_envs_concurrently() {
        let cache = OntologySnapshotCache::new();
        let envs: BTreeSet<String> = ["e1", "e2", "e3", "e4"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let t0 = Instant::now();
        let res = cache
            .load_many_with(
                envs,
                || 1,
                |env| async move {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    Ok(Some(fake_snap(&env, 1)))
                },
            )
            .await
            .unwrap();
        let elapsed = t0.elapsed();
        assert_eq!(res.len(), 4);
        assert!(
            elapsed < Duration::from_millis(130),
            "expected concurrent 4-env load <130ms, got {:?}",
            elapsed
        );
    }
}

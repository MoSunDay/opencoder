//! A/B benchmark and invalidation verification for `OntologySnapshotCache`
//! backed by a real seeded `opencoder_ontology::AppState` across multiple environments.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use opencoder_control::api::project::ontology_changes::OntologySnapshotCache;
use opencoder_control::api::project::ontology_conflicts::{
    build_global_conflicts, AnalysisInput, ConflictOptions,
};
use opencoder_ontology::{
    AppError as OntologyError, AppState as OntologyApp, DataLevel, Entity, EntityType,
    OntologyInspectSnapshot, Relationship, RelationshipType,
};
use opencoder_store::project::{
    OntologyChangeAction, OntologyChangeScope, OntologyTargetKind, ProjectOntologyChange,
};
use opencoder_store::{ProjectGoalRecord, ProjectGoalStatus, ProjectInitiativeRecord};
use uuid::Uuid;

const ENVS: [&str; 3] = ["debug", "staging", "prod"];
const ENTITIES_PER_ENV: usize = 200;
const RELS_PER_ENV: usize = 250;

fn det_uuid(kind: u128, env_idx: usize, item: usize) -> Uuid {
    Uuid::from_u128((kind << 96) | ((env_idx as u128 + 1) << 64) | (item as u128 + 1))
}

async fn load_cached(
    cache: &OntologySnapshotCache,
    ontology: &OntologyApp,
    env_set: &BTreeSet<String>,
    rev: &AtomicU64,
) -> HashMap<String, Arc<OntologyInspectSnapshot>> {
    cache
        .load_many_with(
            env_set.clone(),
            || rev.load(Ordering::SeqCst),
            |env| {
                let ontology = ontology.clone();
                async move {
                    match ontology.inspect_snapshot(&env).await {
                        Ok(s) => Ok(Some(s)),
                        Err(OntologyError::NotFound) => Ok(None),
                        Err(err) => Err(err.to_string()),
                    }
                }
            },
        )
        .await
        .unwrap()
}

async fn seed_ontology(db_path: &std::path::Path) {
    let db = turso::Builder::new_local(db_path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    let now = "2026-12-24T00:00:00Z";
    conn.execute("BEGIN IMMEDIATE", ()).await.unwrap();
    for (idx, env_key) in ENVS.iter().enumerate() {
        let env_num = (idx + 1) as i64;
        let env_body = serde_json::json!({
            "env_num": env_num, "env_key": env_key, "name": env_key, "description": "",
            "initialization_status": "ready", "is_deleted": false, "revision": 1,
            "created_at": now, "updated_at": now,
        })
        .to_string();
        conn.execute(
            "INSERT OR REPLACE INTO environments(env_num, env_key, body) VALUES (?1, ?2, ?3)",
            turso::params![env_num, *env_key, env_body.as_str()],
        )
        .await
        .unwrap();

        let et_id = det_uuid(1, idx, 0);
        let et_body = serde_json::to_string(&EntityType {
            id: et_id,
            env_num,
            type_key: "service".into(),
            name: "Service".into(),
            description: "Service entity".into(),
            is_system: false,
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let et_id_s = et_id.to_string();
        conn.execute(
            "INSERT OR REPLACE INTO entity_types(env_num, id, body) VALUES (?1, ?2, ?3)",
            turso::params![env_num, et_id_s.as_str(), et_body.as_str()],
        )
        .await
        .unwrap();

        let rt_id = det_uuid(2, idx, 0);
        let rt_body = serde_json::to_string(&RelationshipType {
            id: rt_id,
            env_num,
            type_key: "calls".into(),
            name: "Calls".into(),
            description: "Calls dependency".into(),
            is_directory_membership: false,
            is_system: false,
            source_entity_type_id: Some(et_id),
            target_entity_type_ids: vec![et_id],
            revision: 1,
            is_deleted: false,
        })
        .unwrap();
        let rt_id_s = rt_id.to_string();
        conn.execute(
            "INSERT OR REPLACE INTO relationship_types(env_num, id, body) VALUES (?1, ?2, ?3)",
            turso::params![env_num, rt_id_s.as_str(), rt_body.as_str()],
        )
        .await
        .unwrap();

        for e in 0..ENTITIES_PER_ENV {
            let id = det_uuid(3, idx, e);
            let body = serde_json::to_string(&Entity {
                id,
                env_num,
                entity_type_id: et_id,
                name: format!("Service {env_key} #{e}"),
                description: format!("Architecture description for service {e} in {env_key}"),
                data_level: DataLevel::Verified,
                revision: 1,
                is_deleted: false,
            })
            .unwrap();
            let id_s = id.to_string();
            conn.execute(
                "INSERT INTO entities(env_num, id, body) VALUES (?1, ?2, ?3)",
                turso::params![env_num, id_s.as_str(), body.as_str()],
            )
            .await
            .unwrap();
        }
        for r in 0..RELS_PER_ENV {
            let id = det_uuid(4, idx, r);
            let src = det_uuid(3, idx, r % ENTITIES_PER_ENV);
            let dst = det_uuid(3, idx, (r + 1) % ENTITIES_PER_ENV);
            let body = serde_json::to_string(&Relationship {
                id,
                env_num,
                relationship_type_id: rt_id,
                source_entity_id: src,
                target_entity_id: dst,
                description: "runtime RPC call".into(),
                revision: 1,
                is_deleted: false,
                is_pinned: false,
            })
            .unwrap();
            let id_s = id.to_string();
            conn.execute(
                "INSERT INTO relationships(env_num, id, body) VALUES (?1, ?2, ?3)",
                turso::params![env_num, id_s.as_str(), body.as_str()],
            )
            .await
            .unwrap();
        }
    }
    conn.execute("COMMIT", ()).await.unwrap();
}

#[tokio::test]
async fn snapshot_cache_hits_and_invalidation_ab_benchmark() {
    let dir = if std::path::Path::new("/dev/shm").is_dir() {
        tempfile::tempdir_in("/dev/shm").unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let db_path = dir.path().join("ontology.db");
    let files_dir = dir.path().join("files");
    std::fs::create_dir_all(&files_dir).unwrap();
    let ontology = OntologyApp::open(&db_path, &files_dir).await.unwrap();
    seed_ontology(&db_path).await;

    let env_set: BTreeSet<String> = ENVS.iter().map(|s| (*s).to_owned()).collect();
    let cache = OntologySnapshotCache::new();
    let rev = AtomicU64::new(1);

    let target_debug_ent = det_uuid(3, 0, 1);
    let target_prod_ent = det_uuid(3, 2, 10);
    let now = 1_700_000_000_000i64;
    let goals: Vec<ProjectGoalRecord> = (1..=2)
        .map(|n| ProjectGoalRecord {
            summary: Default::default(),
            people: Default::default(),
            id: format!("pg-{n}"),
            title: format!("Goal {n}"),
            detail_md: None,
            status: ProjectGoalStatus::Active,
            sort: n,
            created_at: now,
            updated_at: now,
        })
        .collect();
    let initiatives: Vec<ProjectInitiativeRecord> = vec![];
    let mk_change = |id: &str, scope_id: &str, env_key: &str, target: Uuid| ProjectOntologyChange {
        id: id.into(),
        scope_type: OntologyChangeScope::Project,
        scope_id: scope_id.into(),
        env_key: env_key.into(),
        target_kind: OntologyTargetKind::Entity,
        target_id: target.to_string(),
        action: OntologyChangeAction::Update,
        note: String::new(),
        recorded_revision: Some(1),
        recorded_by: None,
        created_at: now,
        updated_at: now,
    };
    let changes = vec![
        mk_change("oc-1", "pg-1", "debug", target_debug_ent),
        mk_change("oc-2", "pg-2", "debug", target_debug_ent),
        mk_change("oc-3", "pg-1", "prod", target_prod_ent),
    ];
    let opts = ConflictOptions {
        include_archived: false,
        include_adjacent: true,
    };

    // 1. Cold uncached serial baseline
    let cold_iters = 5u32;
    let t0 = Instant::now();
    let mut baseline_conflicts = 0usize;
    for _ in 0..cold_iters {
        let mut snaps = HashMap::new();
        for env in &env_set {
            snaps.insert(env.clone(), ontology.inspect_snapshot(env).await.unwrap());
        }
        let input = AnalysisInput {
            goals: &goals,
            initiatives: &initiatives,
            changes: &changes,
            skips: &[],
            snapshots: &snaps,
            ontology_available: true,
            options: opts,
        };
        baseline_conflicts = build_global_conflicts(&input, None, None, None)
            .conflicts
            .len();
    }
    let cold_serial_ms = t0.elapsed().as_secs_f64() * 1000.0 / cold_iters as f64;
    assert_eq!(baseline_conflicts, 1);

    // 2. Concurrent cold populate
    let t0 = Instant::now();
    let first_snaps = load_cached(&cache, &ontology, &env_set, &rev).await;
    let cold_concurrent_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(first_snaps.len(), ENVS.len());

    // 3. Warm cache hits + zero-clone AnalysisInput
    let warm_iters = 100u32;
    let t0 = Instant::now();
    for _ in 0..warm_iters {
        let snaps = load_cached(&cache, &ontology, &env_set, &rev).await;
        let input = AnalysisInput {
            goals: &goals,
            initiatives: &initiatives,
            changes: &changes,
            skips: &[],
            snapshots: &snaps,
            ontology_available: true,
            options: opts,
        };
        assert_eq!(
            build_global_conflicts(&input, None, None, None)
                .conflicts
                .len(),
            baseline_conflicts
        );
    }
    let warm_ms = t0.elapsed().as_secs_f64() * 1000.0 / warm_iters as f64;

    // 4. Snapshot-only warm hit
    let snap_warm_iters = 200u32;
    let t0 = Instant::now();
    for _ in 0..snap_warm_iters {
        assert_eq!(
            load_cached(&cache, &ontology, &env_set, &rev).await.len(),
            ENVS.len()
        );
    }
    let warm_snapshot_only_ms = t0.elapsed().as_secs_f64() * 1000.0 / snap_warm_iters as f64;

    // 5. Mutation + ontology_rev bump invalidation check
    {
        let db = turso::Builder::new_local(db_path.to_str().unwrap())
            .build()
            .await
            .unwrap();
        let conn = db.connect().unwrap();
        let target_s = target_debug_ent.to_string();
        conn.execute(
            "UPDATE entities SET body = json_set(body, '$.revision', 2) WHERE env_num = 1 AND id = ?1",
            turso::params![target_s.as_str()],
        )
        .await
        .unwrap();
    }
    rev.fetch_add(1, Ordering::SeqCst);
    let refreshed = load_cached(&cache, &ontology, &env_set, &rev).await;
    let updated_ent = refreshed["debug"]
        .entities
        .iter()
        .find(|e| e.id == target_debug_ent)
        .unwrap();
    assert_eq!(
        updated_ent.revision, 2,
        "must observe post-invalidation revision=2"
    );

    let e2e_speedup = cold_serial_ms / warm_ms.max(1e-6);
    let snap_speedup = cold_serial_ms / warm_snapshot_only_ms.max(1e-6);

    let bench = serde_json::json!({
        "dataset": {
            "envs": ENVS.len(),
            "entities_total": ENVS.len() * ENTITIES_PER_ENV,
            "relationships_total": ENVS.len() * RELS_PER_ENV,
        },
        "cold_serial_ms": (cold_serial_ms * 1000.0).round() / 1000.0,
        "cold_concurrent_ms": (cold_concurrent_ms * 1000.0).round() / 1000.0,
        "warm_e2e_ms": (warm_ms * 1000.0).round() / 1000.0,
        "warm_snapshot_only_ms": (warm_snapshot_only_ms * 10000.0).round() / 10000.0,
        "e2e_speedup": (e2e_speedup * 100.0).round() / 100.0,
        "snapshot_only_speedup": (snap_speedup * 100.0).round() / 100.0,
    });
    println!("BENCH_JSON:{bench}");

    let min_e2e = if cfg!(debug_assertions) { 10.0 } else { 15.0 };
    let min_snap = if cfg!(debug_assertions) { 50.0 } else { 100.0 };
    assert!(
        e2e_speedup >= min_e2e,
        "warm e2e conflict speedup {e2e_speedup:.2}x < {min_e2e}x (cold={cold_serial_ms:.3}ms warm={warm_ms:.3}ms)"
    );
    assert!(
        snap_speedup >= min_snap,
        "warm snapshot cache speedup {snap_speedup:.2}x < {min_snap}x"
    );
    ontology.drained().await;
}

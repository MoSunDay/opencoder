mod fixtures;

use super::*;
use fixtures::*;

#[test]
fn detects_all_four_conflict_kinds_and_skips_parent_child_and_directory_noise() {
    let (snaps, e_a, e_b, e_c, e_dir, r_ab) = sample_snapshot();
    let goals = vec![
        goal("g1", "Project One", ProjectGoalStatus::Active),
        goal("g2", "Project Two", ProjectGoalStatus::Active),
        goal("g3", "Archived Project", ProjectGoalStatus::Archived),
    ];
    let initiatives = vec![
        init("i1", Some("g1"), "Init 1A"),
        init("i2", Some("g1"), "Init 1B"),
        init("i3", Some("g2"), "Init 2A"),
    ];
    let changes = vec![
        // g1 direct + i1 child touch same entity A -> NOT a conflict between g1 & i1.
        change(
            "c1",
            OntologyChangeScope::Project,
            "g1",
            OntologyTargetKind::Entity,
            e_a,
            OntologyChangeAction::Update,
            Some(1),
        ),
        change(
            "c2",
            OntologyChangeScope::Initiative,
            "i1",
            OntologyTargetKind::Entity,
            e_a,
            OntologyChangeAction::Update,
            Some(3),
        ),
        // i2 (sibling under g1) ALSO touches A -> intra_project entity_overlap!
        change(
            "c3",
            OntologyChangeScope::Initiative,
            "i2",
            OntologyTargetKind::Entity,
            e_a,
            OntologyChangeAction::Delete,
            Some(3),
        ),
        // g2/i3 touches B (adjacent via r_ab to A) AND touches r_ab (endpoint coupling to A + rel overlap if another touches r_ab).
        change(
            "c4",
            OntologyChangeScope::Initiative,
            "i3",
            OntologyTargetKind::Entity,
            e_b,
            OntologyChangeAction::Update,
            Some(1),
        ),
        change(
            "c5",
            OntologyChangeScope::Initiative,
            "i3",
            OntologyTargetKind::Relationship,
            r_ab,
            OntologyChangeAction::Update,
            Some(1),
        ),
        change(
            "c6",
            OntologyChangeScope::Project,
            "g1",
            OntologyTargetKind::Relationship,
            r_ab,
            OntologyChangeAction::Delete,
            Some(1),
        ),
        // Archived g3 touches A -> excluded by default.
        change(
            "c7",
            OntologyChangeScope::Project,
            "g3",
            OntologyTargetKind::Entity,
            e_a,
            OntologyChangeAction::Update,
            Some(3),
        ),
        // Directory target touched by g2 should NOT trigger adjacent_dependency with A via belongs_to.
        change(
            "c8",
            OntologyChangeScope::Project,
            "g2",
            OntologyTargetKind::Entity,
            e_dir,
            OntologyChangeAction::Update,
            Some(1),
        ),
        // Soft-deleted entity C on i1 shows deleted status and drift check.
        change(
            "c9",
            OntologyChangeScope::Initiative,
            "i1",
            OntologyTargetKind::Entity,
            e_c,
            OntologyChangeAction::Delete,
            Some(1),
        ),
    ];
    let input = AnalysisInput {
        goals: &goals,
        initiatives: &initiatives,
        changes: &changes,
        skips: &[],
        snapshots: &snaps,
        ontology_available: true,
        options: ConflictOptions {
            include_archived: false,
            include_adjacent: true,
        },
    };

    let g1 = build_scope_report(&input, OntologyChangeScope::Project, "g1").unwrap();
    assert!(g1.recorded);
    // Unique entities on g1 = {e_a, e_c}; unique relationships = {r_ab}.
    assert_eq!(g1.summary.entity_count, 2);
    assert_eq!(g1.summary.relationship_count, 1);
    assert_eq!(g1.summary.direct_count, 2);
    assert_eq!(g1.summary.inherited_count, 3);
    assert_eq!(g1.summary.drifted_count, 2); // c1 (rev 1 != 3) and c9 (rev 1 != 2)
    assert_eq!(g1.summary.missing_or_deleted_count, 1); // e_c is soft-deleted

    // Verify all 4 conflict kinds exist.
    assert!(g1
        .conflicts
        .iter()
        .any(|c| c.kind == ConflictKind::EntityOverlap
            && c.relation_scope == ConflictScopeRelation::IntraProject));
    assert!(g1
        .conflicts
        .iter()
        .any(|c| c.kind == ConflictKind::RelationshipOverlap
            && c.relation_scope == ConflictScopeRelation::CrossProject));
    assert!(g1
        .conflicts
        .iter()
        .any(|c| c.kind == ConflictKind::EntityRelationshipCoupling
            && c.relation_scope == ConflictScopeRelation::CrossProject));
    assert!(g1
        .conflicts
        .iter()
        .any(|c| c.kind == ConflictKind::AdjacentDependency && c.via_relationship.is_some()));
    // No archived g3 conflict, no directory-edge false positive, no g1-vs-i1 parent-child conflict.
    assert!(!g1
        .conflicts
        .iter()
        .any(|c| c.remote.scope_id.as_deref() == Some("g3")));
    assert!(!g1
        .conflicts
        .iter()
        .any(|c| c.remote.target_id == e_dir.to_string()));
    assert!(!g1.conflicts.iter().any(|c| {
        (c.local.change_id.as_deref() == Some("c1") && c.remote.change_id.as_deref() == Some("c2"))
            || (c.local.change_id.as_deref() == Some("c2")
                && c.remote.change_id.as_deref() == Some("c1"))
    }));

    // With include_archived=true, g3 conflict surfaces; with include_adjacent=false, adjacent disappears.
    let archived_input = AnalysisInput {
        options: ConflictOptions {
            include_archived: true,
            include_adjacent: false,
        },
        ..input
    };
    let g1_arch = build_scope_report(&archived_input, OntologyChangeScope::Project, "g1").unwrap();
    assert!(g1_arch
        .conflicts
        .iter()
        .any(|c| c.remote.scope_id.as_deref() == Some("g3")));
    assert!(!g1_arch
        .conflicts
        .iter()
        .any(|c| c.kind == ConflictKind::AdjacentDependency));
}

#[test]
fn preflight_and_global_conflicts_work_and_degrade_when_ontology_unavailable() {
    let (snaps, e_a, e_b, _, _, _) = sample_snapshot();
    let goals = vec![
        goal("g1", "Project One", ProjectGoalStatus::Active),
        goal("g2", "Project Two", ProjectGoalStatus::Active),
    ];
    let changes = vec![change(
        "c1",
        OntologyChangeScope::Project,
        "g1",
        OntologyTargetKind::Entity,
        e_a,
        OntologyChangeAction::Update,
        Some(3),
    )];

    let input = AnalysisInput {
        goals: &goals,
        initiatives: &[],
        changes: &changes,
        skips: &[],
        snapshots: &snaps,
        ontology_available: true,
        options: ConflictOptions {
            include_archived: false,
            include_adjacent: true,
        },
    };
    let proposed = vec![ProposedChange {
        env_key: "debug".into(),
        target_kind: OntologyTargetKind::Entity,
        target_id: e_b.to_string(),
        action: OntologyChangeAction::Update,
        note: "check".into(),
    }];
    let preflight = check_proposed_changes(
        &input,
        Some((OntologyChangeScope::Project, "g2")),
        &proposed,
    );
    assert_eq!(preflight.summary.low_conflicts, 1);
    assert_eq!(
        preflight.conflicts[0].kind,
        ConflictKind::AdjacentDependency
    );

    // Excluding g1 itself when preflighting same entity yields 0 conflicts.
    let self_check = check_proposed_changes(
        &input,
        Some((OntologyChangeScope::Project, "g1")),
        &[ProposedChange {
            env_key: "debug".into(),
            target_kind: OntologyTargetKind::Entity,
            target_id: e_a.to_string(),
            action: OntologyChangeAction::Update,
            note: String::new(),
        }],
    );
    assert_eq!(self_check.summary.total_conflicts, 0);

    // Unavailable Ontology degrades gracefully to direct overlap detection.
    let empty_snaps: HashMap<String, OntologyInspectSnapshot> = HashMap::new();
    let changes_two = vec![
        changes[0].clone(),
        change(
            "c2",
            OntologyChangeScope::Project,
            "g2",
            OntologyTargetKind::Entity,
            e_a,
            OntologyChangeAction::Update,
            None,
        ),
    ];
    let degraded = AnalysisInput {
        goals: &goals,
        initiatives: &[],
        changes: &changes_two,
        skips: &[],
        snapshots: &empty_snaps,
        ontology_available: false,
        options: ConflictOptions::default(),
    };
    let global = build_global_conflicts(&degraded, None, None, None);
    assert!(!global.ontology_available);
    assert_eq!(global.summary.high_conflicts, 1);
    let summaries = build_overview_summaries(&degraded);
    assert!(summaries.goals["g1"].has_conflicts);
    assert_eq!(summaries.goals["g2"].high_conflict_count, 1);
}

#[test]
fn skipped_projection_populates_overview_and_yields_to_recorded_changes() {
    let goals = vec![
        goal("g1", "Skipped Project", ProjectGoalStatus::Active),
        goal("g2", "Normal Project", ProjectGoalStatus::Active),
    ];
    let initiatives = vec![init("i1", Some("g1"), "Child Init")];
    let skips = vec![opencoder_store::project::ProjectOntologySkip {
        scope_type: OntologyChangeScope::Project,
        scope_id: "g1".into(),
        note: "pure docs".into(),
        skipped_by: Some("alice".into()),
        updated_at: 100,
    }];
    let empty_snaps: HashMap<String, OntologyInspectSnapshot> = HashMap::new();

    // Fast path when changes is empty still surfaces skipped state.
    let empty_input = AnalysisInput {
        goals: &goals,
        initiatives: &initiatives,
        changes: &[],
        skips: &skips,
        snapshots: &empty_snaps,
        ontology_available: true,
        options: ConflictOptions::default(),
    };
    let overview = build_overview_summaries(&empty_input);
    assert!(overview.goals["g1"].skipped);
    assert!(!overview.goals["g1"].recorded);
    assert!(!overview.goals["g2"].skipped);
    let report = build_scope_report(&empty_input, OntologyChangeScope::Project, "g1").unwrap();
    assert!(report.skipped);
    assert!(!report.recorded);
    assert_eq!(report.skip_note, "pure docs");

    // If a child initiative records a change, parent project reports recorded=true and skipped=false.
    let e_a = uuid::Uuid::new_v4();
    let changes = vec![change(
        "c1",
        OntologyChangeScope::Initiative,
        "i1",
        OntologyTargetKind::Entity,
        e_a,
        OntologyChangeAction::Update,
        Some(1),
    )];
    let mixed_input = AnalysisInput {
        changes: &changes,
        ..empty_input
    };
    let report_after =
        build_scope_report(&mixed_input, OntologyChangeScope::Project, "g1").unwrap();
    assert!(report_after.recorded);
    assert!(!report_after.skipped);
    assert!(report_after.skip_note.is_empty());
}

#[test]
fn indexed_overview_summaries_match_per_scope_report_and_achieve_50x_speedup() {
    use opencoder_ontology::{
        DataLevel, Entity, EntityType, OntologyInspectSnapshot, Relationship, RelationshipType,
    };
    use std::time::Instant;

    let num_goals = 60usize;
    let num_inits = 250usize;
    let num_entities = 80usize;
    let num_rels = 60usize;
    let num_changes = 500usize;

    let et_id = uuid(0x1001);
    let rt_id = uuid(0x2001);
    let entity_ids: Vec<_> = (0..num_entities)
        .map(|i| uuid(0x10_0000 + i as u128))
        .collect();
    let rel_ids: Vec<_> = (0..num_rels).map(|i| uuid(0x20_0000 + i as u128)).collect();

    let entities: Vec<Entity> = entity_ids
        .iter()
        .enumerate()
        .map(|(i, id)| Entity {
            id: *id,
            env_num: 1,
            entity_type_id: et_id,
            name: format!("Entity-{i}"),
            description: String::new(),
            data_level: DataLevel::Stable,
            revision: 3,
            is_deleted: i % 17 == 0,
        })
        .collect();
    let relationships: Vec<Relationship> = rel_ids
        .iter()
        .enumerate()
        .map(|(i, id)| Relationship {
            id: *id,
            env_num: 1,
            relationship_type_id: rt_id,
            source_entity_id: entity_ids[i % num_entities],
            target_entity_id: entity_ids[(i * 7 + 3) % num_entities],
            description: format!("rel-{i}"),
            revision: 2,
            is_deleted: i % 19 == 0,
            is_pinned: false,
        })
        .collect();

    let snap = OntologyInspectSnapshot {
        env_key: "debug".into(),
        env_num: 1,
        entity_types: vec![EntityType {
            id: et_id,
            env_num: 1,
            type_key: "component".into(),
            name: "Component".into(),
            description: String::new(),
            is_system: false,
            revision: 1,
            is_deleted: false,
        }],
        relationship_types: vec![RelationshipType {
            id: rt_id,
            env_num: 1,
            type_key: "depends_on".into(),
            name: "depends_on".into(),
            description: String::new(),
            is_directory_membership: false,
            is_system: false,
            source_entity_type_id: Some(et_id),
            target_entity_type_ids: vec![et_id],
            revision: 1,
            is_deleted: false,
        }],
        entities,
        relationships,
    };
    let mut snapshots = HashMap::new();
    snapshots.insert("debug".to_string(), snap);

    let goals: Vec<ProjectGoalRecord> = (0..num_goals)
        .map(|g| {
            goal(
                &format!("pg-{g:03}"),
                &format!("Goal {g}"),
                if g % 15 == 0 {
                    ProjectGoalStatus::Archived
                } else {
                    ProjectGoalStatus::Active
                },
            )
        })
        .collect();
    let initiatives: Vec<ProjectInitiativeRecord> = (0..num_inits)
        .map(|i| {
            let gid = (i < num_inits - 10).then(|| format!("pg-{:03}", i % num_goals));
            init(&format!("pi-{i:03}"), gid.as_deref(), &format!("Init {i}"))
        })
        .collect();

    let changes: Vec<ProjectOntologyChange> = (0..num_changes)
        .map(|c| {
            let (scope_type, scope_id) = if c % 4 == 0 {
                (
                    OntologyChangeScope::Project,
                    format!("pg-{:03}", (c * 3) % num_goals),
                )
            } else {
                (
                    OntologyChangeScope::Initiative,
                    format!("pi-{:03}", (c * 5) % num_inits),
                )
            };
            let (target_kind, target_id) = if c % 3 != 0 {
                (
                    OntologyTargetKind::Entity,
                    entity_ids[(c * 11) % num_entities],
                )
            } else {
                (
                    OntologyTargetKind::Relationship,
                    rel_ids[(c * 13) % num_rels],
                )
            };
            change(
                &format!("chg-{c:04}"),
                scope_type,
                &scope_id,
                target_kind,
                target_id,
                if c % 2 == 0 {
                    OntologyChangeAction::Update
                } else {
                    OntologyChangeAction::Delete
                },
                Some(if c % 5 == 0 { 1 } else { 3 }),
            )
        })
        .collect();

    let skips: Vec<ProjectOntologySkip> = (0..20)
        .map(|s| ProjectOntologySkip {
            scope_type: if s % 2 == 0 {
                OntologyChangeScope::Project
            } else {
                OntologyChangeScope::Initiative
            },
            scope_id: if s % 2 == 0 {
                format!("pg-{:03}", s % num_goals)
            } else {
                format!("pi-{:03}", s % num_inits)
            },
            note: "n/a".into(),
            skipped_by: Some("tester".into()),
            updated_at: 1,
        })
        .collect();

    let input = AnalysisInput {
        goals: &goals,
        initiatives: &initiatives,
        changes: &changes,
        skips: &skips,
        snapshots: &snapshots,
        ontology_available: true,
        options: ConflictOptions {
            include_archived: false,
            include_adjacent: true,
        },
    };

    // Baseline: legacy loop calling build_scope_report per goal & per initiative.
    let t_legacy = Instant::now();
    let mut legacy_goals = HashMap::with_capacity(goals.len());
    let mut legacy_inits = HashMap::with_capacity(initiatives.len());
    for g in &goals {
        if let Some(r) = build_scope_report(&input, OntologyChangeScope::Project, &g.id) {
            legacy_goals.insert(g.id.clone(), r.summary);
        }
    }
    for i in &initiatives {
        if let Some(r) = build_scope_report(&input, OntologyChangeScope::Initiative, &i.id) {
            legacy_inits.insert(i.id.clone(), r.summary);
        }
    }
    let legacy_ms = t_legacy.elapsed().as_secs_f64() * 1000.0;

    // Optimized: single-pass ContextIndex + inverted-index bucketing.
    let t_fast = Instant::now();
    let fast = build_overview_summaries(&input);
    let fast_ms = t_fast.elapsed().as_secs_f64() * 1000.0;
    let speedup = legacy_ms / fast_ms.max(0.001);

    assert_eq!(fast.goals.len(), legacy_goals.len());
    for (id, expected) in &legacy_goals {
        assert_eq!(
            serde_json::to_value(fast.goals.get(id).unwrap()).unwrap(),
            serde_json::to_value(expected).unwrap(),
            "goal summary mismatch for {id}"
        );
    }
    assert_eq!(fast.initiatives.len(), legacy_inits.len());
    for (id, expected) in &legacy_inits {
        assert_eq!(
            serde_json::to_value(fast.initiatives.get(id).unwrap()).unwrap(),
            serde_json::to_value(expected).unwrap(),
            "initiative summary mismatch for {id}"
        );
    }

    println!(
        "ONTOLOGY_OVERVIEW_BENCH: scopes={} changes={} legacy_ms={:.3} fast_ms={:.3} speedup={:.1}x",
        num_goals + num_inits,
        num_changes,
        legacy_ms,
        fast_ms,
        speedup
    );
    assert!(
        speedup >= 50.0,
        "expected >=50x speedup (legacy={legacy_ms:.3}ms, fast={fast_ms:.3}ms, speedup={speedup:.1}x)"
    );
}

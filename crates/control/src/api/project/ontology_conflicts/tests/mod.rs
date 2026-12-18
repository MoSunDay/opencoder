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
    let empty_snaps = HashMap::new();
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

//! Scope report, global conflict report, dry-run preflight, and overview summary projections.

use super::pair::{detect_pair, item_from_change, sort_conflicts, NormalizedItem};
use super::resolve::ContextIndex;
use super::{
    AnalysisInput, ChangeSummary, ConflictSeverity, EnrichedEntityChange,
    EnrichedRelationshipChange, GlobalConflictSummary, GlobalConflictsReport, OntologyConflict,
    OverviewSummaries, ProposedChange, ScopeOntologyReport,
};
use opencoder_store::project::{OntologyChangeScope, OntologyTargetKind, ProjectOntologySkip};
use std::collections::HashSet;

fn find_skip<'a>(
    skips: &'a [ProjectOntologySkip],
    scope_type: OntologyChangeScope,
    scope_id: &str,
) -> Option<&'a ProjectOntologySkip> {
    skips
        .iter()
        .find(|s| s.scope_type == scope_type && s.scope_id == scope_id)
}

fn summarize_scope(
    entities: &[EnrichedEntityChange],
    relationships: &[EnrichedRelationshipChange],
    conflicts: &[OntologyConflict],
    raw_skipped: bool,
) -> ChangeSummary {
    let unique_entities: HashSet<(&str, &str)> = entities
        .iter()
        .map(|e| (e.change.env_key.as_str(), e.change.target_id.as_str()))
        .collect();
    let unique_relationships: HashSet<(&str, &str)> = relationships
        .iter()
        .map(|r| (r.change.env_key.as_str(), r.change.target_id.as_str()))
        .collect();
    let direct_count = entities.iter().filter(|e| e.direct).count()
        + relationships.iter().filter(|r| r.direct).count();
    let inherited_count = entities.iter().filter(|e| !e.direct).count()
        + relationships.iter().filter(|r| !r.direct).count();
    let drifted_count = entities
        .iter()
        .filter(|e| e.resolved.revision_drifted)
        .count()
        + relationships
            .iter()
            .filter(|r| r.resolved.revision_drifted)
            .count();
    let missing_or_deleted_count = entities
        .iter()
        .filter(|e| matches!(e.resolved.status.as_str(), "missing" | "deleted"))
        .count()
        + relationships
            .iter()
            .filter(|r| matches!(r.resolved.status.as_str(), "missing" | "deleted"))
            .count();
    let count_sev = |sev| conflicts.iter().filter(|c| c.severity == sev).count();
    let recorded = !entities.is_empty() || !relationships.is_empty();
    ChangeSummary {
        recorded,
        skipped: raw_skipped && !recorded,
        entity_count: unique_entities.len(),
        relationship_count: unique_relationships.len(),
        direct_count,
        inherited_count,
        conflict_count: conflicts.len(),
        high_conflict_count: count_sev(ConflictSeverity::High),
        medium_conflict_count: count_sev(ConflictSeverity::Medium),
        low_conflict_count: count_sev(ConflictSeverity::Low),
        drifted_count,
        missing_or_deleted_count,
        has_conflicts: !conflicts.is_empty(),
    }
}

/// Build the full enriched change & conflict report for a single Project or Initiative.
pub fn build_scope_report<S: std::borrow::Borrow<opencoder_ontology::OntologyInspectSnapshot>>(
    input: &AnalysisInput<'_, S>,
    scope_type: OntologyChangeScope,
    scope_id: &str,
) -> Option<ScopeOntologyReport> {
    let ctx = ContextIndex::build(
        input.goals,
        input.initiatives,
        input.snapshots,
        input.ontology_available,
    );
    let header = ctx.scope_header(scope_type, scope_id)?;
    let child_ids: HashSet<&str> = match scope_type {
        OntologyChangeScope::Project => ctx
            .child_initiatives
            .get(scope_id)
            .into_iter()
            .flatten()
            .map(|i| i.id.as_str())
            .collect(),
        OntologyChangeScope::Initiative => HashSet::new(),
    };

    let mut entities = Vec::new();
    let mut relationships = Vec::new();
    let mut local_items = Vec::new();
    let mut all_items = Vec::new();

    for change in input.changes {
        let Some(norm) = item_from_change(&ctx, change) else {
            continue;
        };
        let is_direct = change.scope_type == scope_type && change.scope_id == scope_id;
        let is_inherited = scope_type == OntologyChangeScope::Project
            && change.scope_type == OntologyChangeScope::Initiative
            && child_ids.contains(change.scope_id.as_str());
        if is_direct || is_inherited {
            match change.target_kind {
                OntologyTargetKind::Entity => {
                    entities.push(ctx.enrich_entity(change, is_direct));
                }
                OntologyTargetKind::Relationship => {
                    relationships.push(ctx.enrich_relationship(change, is_direct));
                }
            }
            local_items.push(norm.clone());
        }
        all_items.push(norm);
    }

    let local_ids: HashSet<&str> = local_items
        .iter()
        .filter_map(|item| item.change_id.as_deref())
        .collect();
    let mut conflicts = Vec::new();
    let mut seen_internal: HashSet<(&str, &str)> = HashSet::new();
    for local in &local_items {
        for remote in &all_items {
            if !input.options.include_archived && remote.archived {
                continue;
            }
            let local_id = local.change_id.as_deref().unwrap_or_default();
            let remote_id = remote.change_id.as_deref().unwrap_or_default();
            if local_ids.contains(remote_id) {
                let ordered = if local_id <= remote_id {
                    (local_id, remote_id)
                } else {
                    (remote_id, local_id)
                };
                if !seen_internal.insert(ordered) {
                    continue;
                }
            }
            conflicts.extend(detect_pair(
                &ctx,
                local,
                remote,
                input.options.include_adjacent,
            ));
        }
    }
    sort_conflicts(&mut conflicts);
    let skip_row = find_skip(input.skips, scope_type, scope_id);
    let summary = summarize_scope(&entities, &relationships, &conflicts, skip_row.is_some());
    let skip_note = if summary.skipped {
        skip_row.map(|s| s.note.clone()).unwrap_or_default()
    } else {
        String::new()
    };
    Some(ScopeOntologyReport {
        scope: header,
        recorded: summary.recorded,
        skipped: summary.skipped,
        skip_note,
        ontology_available: input.ontology_available,
        summary,
        entities,
        relationships,
        conflicts,
    })
}

/// Build global (or filtered by goal/initiative/env) conflict report across all recorded changes.
pub fn build_global_conflicts<
    S: std::borrow::Borrow<opencoder_ontology::OntologyInspectSnapshot>,
>(
    input: &AnalysisInput<'_, S>,
    goal_filter: Option<&str>,
    initiative_filter: Option<&str>,
    env_filter: Option<&str>,
) -> GlobalConflictsReport {
    let ctx = ContextIndex::build(
        input.goals,
        input.initiatives,
        input.snapshots,
        input.ontology_available,
    );
    let items: Vec<NormalizedItem> = input
        .changes
        .iter()
        .filter_map(|c| item_from_change(&ctx, c))
        .filter(|item| input.options.include_archived || !item.archived)
        .filter(|item| env_filter.is_none_or(|env| item.env_key == env))
        .collect();

    let mut recorded_projects = HashSet::new();
    let mut recorded_initiatives = HashSet::new();
    let mut unique_entities = HashSet::new();
    let mut unique_relationships = HashSet::new();
    for item in &items {
        if let Some(gid) = item.goal_id.as_deref() {
            recorded_projects.insert(gid);
        }
        if item.scope_type == Some(OntologyChangeScope::Initiative) {
            if let Some(sid) = item.scope_id.as_deref() {
                recorded_initiatives.insert(sid);
            }
        }
        match item.target_kind {
            OntologyTargetKind::Entity => {
                unique_entities.insert((item.env_key.as_str(), item.target_id.as_str()));
            }
            OntologyTargetKind::Relationship => {
                unique_relationships.insert((item.env_key.as_str(), item.target_id.as_str()));
            }
        }
    }

    let matches_filter = |item: &NormalizedItem| -> bool {
        let goal_ok = goal_filter.is_none_or(|g| item.goal_id.as_deref() == Some(g));
        let init_ok = initiative_filter.is_none_or(|i| {
            item.scope_type == Some(OntologyChangeScope::Initiative)
                && item.scope_id.as_deref() == Some(i)
        });
        goal_ok && init_ok
    };

    let mut conflicts = Vec::new();
    for i in 0..items.len() {
        for j in (i + 1)..items.len() {
            let (a, b) = (&items[i], &items[j]);
            if (goal_filter.is_some() || initiative_filter.is_some())
                && !(matches_filter(a) || matches_filter(b))
            {
                continue;
            }
            let (local, remote) = if matches_filter(b) && !matches_filter(a) {
                (b, a)
            } else {
                (a, b)
            };
            conflicts.extend(detect_pair(
                &ctx,
                local,
                remote,
                input.options.include_adjacent,
            ));
        }
    }
    sort_conflicts(&mut conflicts);
    let count_sev = |sev| conflicts.iter().filter(|c| c.severity == sev).count();
    GlobalConflictsReport {
        ontology_available: input.ontology_available,
        summary: GlobalConflictSummary {
            recorded_projects: recorded_projects.len(),
            recorded_initiatives: recorded_initiatives.len(),
            total_entities: unique_entities.len(),
            total_relationships: unique_relationships.len(),
            total_conflicts: conflicts.len(),
            high_conflicts: count_sev(ConflictSeverity::High),
            medium_conflicts: count_sev(ConflictSeverity::Medium),
            low_conflicts: count_sev(ConflictSeverity::Low),
        },
        conflicts,
    }
}

/// Dry-run preflight conflict check for proposed changes before persisting.
pub fn check_proposed_changes<
    S: std::borrow::Borrow<opencoder_ontology::OntologyInspectSnapshot>,
>(
    input: &AnalysisInput<'_, S>,
    exclude_scope: Option<(OntologyChangeScope, &str)>,
    proposed: &[ProposedChange],
) -> GlobalConflictsReport {
    let ctx = ContextIndex::build(
        input.goals,
        input.initiatives,
        input.snapshots,
        input.ontology_available,
    );
    let exclude_header = exclude_scope.and_then(|(kind, id)| ctx.scope_header(kind, id));
    let existing: Vec<NormalizedItem> = input
        .changes
        .iter()
        .filter_map(|c| item_from_change(&ctx, c))
        .filter(|item| input.options.include_archived || !item.archived)
        .collect();

    let mut conflicts = Vec::new();
    for (idx, p) in proposed.iter().enumerate() {
        let local = NormalizedItem {
            change_id: Some(format!("proposed-{idx}")),
            scope_type: exclude_scope.map(|(k, _)| k),
            scope_id: exclude_scope.map(|(_, id)| id.to_owned()),
            scope_title: exclude_header
                .as_ref()
                .map(|h| h.title.clone())
                .unwrap_or_else(|| "待录入变更".into()),
            goal_id: exclude_header.as_ref().and_then(|h| h.goal_id.clone()),
            goal_title: exclude_header.as_ref().and_then(|h| h.goal_title.clone()),
            archived: false,
            env_key: p.env_key.clone(),
            target_kind: p.target_kind,
            target_id: p.target_id.clone(),
            action: p.action,
            note: p.note.clone(),
        };
        for remote in &existing {
            conflicts.extend(detect_pair(
                &ctx,
                &local,
                remote,
                input.options.include_adjacent,
            ));
        }
    }
    sort_conflicts(&mut conflicts);
    let count_sev = |sev| conflicts.iter().filter(|c| c.severity == sev).count();
    GlobalConflictsReport {
        ontology_available: input.ontology_available,
        summary: GlobalConflictSummary {
            recorded_projects: 0,
            recorded_initiatives: 0,
            total_entities: proposed
                .iter()
                .filter(|p| p.target_kind == OntologyTargetKind::Entity)
                .count(),
            total_relationships: proposed
                .iter()
                .filter(|p| p.target_kind == OntologyTargetKind::Relationship)
                .count(),
            total_conflicts: conflicts.len(),
            high_conflicts: count_sev(ConflictSeverity::High),
            medium_conflicts: count_sev(ConflictSeverity::Medium),
            low_conflicts: count_sev(ConflictSeverity::Low),
        },
        conflicts,
    }
}

/// Lightweight per-goal and per-initiative summaries attached to `GET /api/project/overview`.
/// Delegates to [`super::overview_index::build_overview_summaries`] (single `ContextIndex`
/// + inverted-index O(C) conflict bucketing).
pub fn build_overview_summaries<
    S: std::borrow::Borrow<opencoder_ontology::OntologyInspectSnapshot>,
>(
    input: &AnalysisInput<'_, S>,
) -> OverviewSummaries {
    super::overview_index::build_overview_summaries(input)
}

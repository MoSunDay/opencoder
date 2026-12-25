//! Single-pass O(G + I + S + C + K) overview summary aggregator for
//! `GET /api/project/overview`. Builds [`ContextIndex`] once and indexes
//! remote candidates by target/endpoint so every scope's `ChangeSummary`
//! matches `build_scope_report` without `O((G+I)*C^2)` repeated work.

use super::pair::{conflict_relation, item_from_change, NormalizedItem};
use super::resolve::ContextIndex;
use super::{AnalysisInput, ChangeSummary, OverviewSummaries};
use opencoder_store::project::{OntologyChangeScope, OntologyTargetKind};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

struct IndexedChange<'a> {
    item: NormalizedItem,
    change_id: &'a str,
    env_key: &'a str,
    target_kind: OntologyTargetKind,
    target_id: &'a str,
    entity_uuid: Option<Uuid>,
    rel_endpoints: Option<(Uuid, Uuid)>,
    drifted: bool,
    missing_or_deleted: bool,
    remote_eligible: bool,
}

struct RemoteIndexes<'a> {
    entity_by_target: HashMap<(&'a str, &'a str), Vec<usize>>,
    entity_by_uuid: HashMap<(&'a str, Uuid), Vec<usize>>,
    rel_by_target: HashMap<(&'a str, &'a str), Vec<usize>>,
    rel_by_endpoint: HashMap<(&'a str, Uuid), Vec<usize>>,
}

impl<'a> RemoteIndexes<'a> {
    fn build(indexed: &[IndexedChange<'a>]) -> Self {
        let mut entity_by_target: HashMap<(&'a str, &'a str), Vec<usize>> = HashMap::new();
        let mut entity_by_uuid: HashMap<(&'a str, Uuid), Vec<usize>> = HashMap::new();
        let mut rel_by_target: HashMap<(&'a str, &'a str), Vec<usize>> = HashMap::new();
        let mut rel_by_endpoint: HashMap<(&'a str, Uuid), Vec<usize>> = HashMap::new();
        for (idx, ch) in indexed.iter().enumerate() {
            if !ch.remote_eligible {
                continue;
            }
            match ch.target_kind {
                OntologyTargetKind::Entity => {
                    entity_by_target
                        .entry((ch.env_key, ch.target_id))
                        .or_default()
                        .push(idx);
                    if let Some(u) = ch.entity_uuid {
                        entity_by_uuid.entry((ch.env_key, u)).or_default().push(idx);
                    }
                }
                OntologyTargetKind::Relationship => {
                    rel_by_target
                        .entry((ch.env_key, ch.target_id))
                        .or_default()
                        .push(idx);
                    if let Some((src, dst)) = ch.rel_endpoints {
                        rel_by_endpoint
                            .entry((ch.env_key, src))
                            .or_default()
                            .push(idx);
                        if dst != src {
                            rel_by_endpoint
                                .entry((ch.env_key, dst))
                                .or_default()
                                .push(idx);
                        }
                    }
                }
            }
        }
        Self {
            entity_by_target,
            entity_by_uuid,
            rel_by_target,
            rel_by_endpoint,
        }
    }
}

/// Compute `ChangeSummary` for every Goal and Initiative in one indexed pass.
pub(super) fn build_overview_summaries<
    S: std::borrow::Borrow<opencoder_ontology::OntologyInspectSnapshot>,
>(
    input: &AnalysisInput<'_, S>,
) -> OverviewSummaries {
    let mut goals = HashMap::with_capacity(input.goals.len());
    let mut initiatives = HashMap::with_capacity(input.initiatives.len());
    let skip_set: HashSet<(OntologyChangeScope, &str)> = input
        .skips
        .iter()
        .map(|s| (s.scope_type, s.scope_id.as_str()))
        .collect();

    if input.changes.is_empty() {
        for g in input.goals {
            goals.insert(
                g.id.clone(),
                ChangeSummary {
                    skipped: skip_set.contains(&(OntologyChangeScope::Project, g.id.as_str())),
                    ..ChangeSummary::default()
                },
            );
        }
        for i in input.initiatives {
            initiatives.insert(
                i.id.clone(),
                ChangeSummary {
                    skipped: skip_set.contains(&(OntologyChangeScope::Initiative, i.id.as_str())),
                    ..ChangeSummary::default()
                },
            );
        }
        return OverviewSummaries { goals, initiatives };
    }

    let ctx = ContextIndex::build(
        input.goals,
        input.initiatives,
        input.snapshots,
        input.ontology_available,
    );
    let mut indexed: Vec<IndexedChange<'_>> = Vec::with_capacity(input.changes.len());
    let mut scopes: HashMap<(OntologyChangeScope, &str), Vec<(usize, bool)>> = HashMap::new();

    for change in input.changes {
        let Some(item) = item_from_change(&ctx, change) else {
            continue;
        };
        let (entity_uuid, rel_endpoints, drifted, missing_or_deleted) = match change.target_kind {
            OntologyTargetKind::Entity => {
                let res = ctx.resolve_entity(
                    &change.env_key,
                    &change.target_id,
                    change.recorded_revision,
                );
                (
                    Uuid::parse_str(&change.target_id).ok(),
                    None,
                    res.revision_drifted,
                    matches!(res.status.as_str(), "missing" | "deleted"),
                )
            }
            OntologyTargetKind::Relationship => {
                let res = ctx.resolve_relationship(
                    &change.env_key,
                    &change.target_id,
                    change.recorded_revision,
                );
                (
                    None,
                    ctx.relationship_endpoints(&change.env_key, &change.target_id),
                    res.revision_drifted,
                    matches!(res.status.as_str(), "missing" | "deleted"),
                )
            }
        };
        let remote_eligible = input.options.include_archived || !item.archived;
        let idx = indexed.len();
        let parent_goal = if change.scope_type == OntologyChangeScope::Initiative {
            ctx.initiatives
                .get(change.scope_id.as_str())
                .and_then(|init| init.goal_id.as_deref())
                .filter(|gid| ctx.goals.contains_key(*gid))
        } else {
            None
        };
        indexed.push(IndexedChange {
            item,
            change_id: change.id.as_str(),
            env_key: change.env_key.as_str(),
            target_kind: change.target_kind,
            target_id: change.target_id.as_str(),
            entity_uuid,
            rel_endpoints,
            drifted,
            missing_or_deleted,
            remote_eligible,
        });
        scopes
            .entry((change.scope_type, change.scope_id.as_str()))
            .or_default()
            .push((idx, true));
        if let Some(gid) = parent_goal {
            scopes
                .entry((OntologyChangeScope::Project, gid))
                .or_default()
                .push((idx, false));
        }
    }

    let remotes = RemoteIndexes::build(&indexed);
    let include_adjacent = input.options.include_adjacent;
    for g in input.goals {
        let key = (OntologyChangeScope::Project, g.id.as_str());
        let summary = compute_scope_summary(
            &ctx,
            &indexed,
            &remotes,
            scopes.get(&key).map(Vec::as_slice),
            skip_set.contains(&key),
            include_adjacent,
        );
        goals.insert(g.id.clone(), summary);
    }
    for i in input.initiatives {
        let key = (OntologyChangeScope::Initiative, i.id.as_str());
        let summary = compute_scope_summary(
            &ctx,
            &indexed,
            &remotes,
            scopes.get(&key).map(Vec::as_slice),
            skip_set.contains(&key),
            include_adjacent,
        );
        initiatives.insert(i.id.clone(), summary);
    }
    OverviewSummaries { goals, initiatives }
}

fn accept_pair<'a>(
    local: &IndexedChange<'a>,
    remote: &IndexedChange<'a>,
    local_ids: &HashSet<&'a str>,
    seen_internal: &mut HashSet<(&'a str, &'a str)>,
) -> bool {
    if local_ids.contains(remote.change_id) {
        let ordered = if local.change_id <= remote.change_id {
            (local.change_id, remote.change_id)
        } else {
            (remote.change_id, local.change_id)
        };
        if !seen_internal.insert(ordered) {
            return false;
        }
    }
    conflict_relation(&local.item, &remote.item).is_some()
}

fn compute_scope_summary<'a>(
    ctx: &ContextIndex<'_>,
    indexed: &[IndexedChange<'a>],
    remotes: &RemoteIndexes<'a>,
    members: Option<&[(usize, bool)]>,
    raw_skipped: bool,
    include_adjacent: bool,
) -> ChangeSummary {
    let Some(members) = members.filter(|m| !m.is_empty()) else {
        return ChangeSummary {
            skipped: raw_skipped,
            ..ChangeSummary::default()
        };
    };

    let mut unique_entities: HashSet<(&str, &str)> = HashSet::new();
    let mut unique_relationships: HashSet<(&str, &str)> = HashSet::new();
    let mut local_ids: HashSet<&'a str> = HashSet::with_capacity(members.len());
    let (mut direct_count, mut inherited_count, mut drifted_count, mut missing_or_deleted_count) =
        (0usize, 0usize, 0usize, 0usize);

    for &(idx, is_direct) in members {
        let ch = &indexed[idx];
        local_ids.insert(ch.change_id);
        if is_direct {
            direct_count += 1;
        } else {
            inherited_count += 1;
        }
        if ch.drifted {
            drifted_count += 1;
        }
        if ch.missing_or_deleted {
            missing_or_deleted_count += 1;
        }
        match ch.target_kind {
            OntologyTargetKind::Entity => {
                unique_entities.insert((ch.env_key, ch.target_id));
            }
            OntologyTargetKind::Relationship => {
                unique_relationships.insert((ch.env_key, ch.target_id));
            }
        }
    }

    let (mut high, mut medium, mut low) = (0usize, 0usize, 0usize);
    let mut seen_internal: HashSet<(&'a str, &'a str)> = HashSet::new();

    for &(local_idx, _) in members {
        let local = &indexed[local_idx];
        match local.target_kind {
            OntologyTargetKind::Entity => {
                if let Some(cands) = remotes
                    .entity_by_target
                    .get(&(local.env_key, local.target_id))
                {
                    for &r_idx in cands {
                        if accept_pair(local, &indexed[r_idx], &local_ids, &mut seen_internal) {
                            high += 1;
                        }
                    }
                }
                if let Some(u) = local.entity_uuid {
                    if let Some(cands) = remotes.rel_by_endpoint.get(&(local.env_key, u)) {
                        for &r_idx in cands {
                            if accept_pair(local, &indexed[r_idx], &local_ids, &mut seen_internal) {
                                medium += 1;
                            }
                        }
                    }
                    if include_adjacent {
                        if let Some(edges) = ctx
                            .envs
                            .get(local.env_key)
                            .and_then(|e| e.semantic_edges.get(&u))
                        {
                            let mut neighbor_counts: HashMap<Uuid, usize> = HashMap::new();
                            for rel in edges {
                                let other = if rel.source_entity_id == u {
                                    rel.target_entity_id
                                } else {
                                    rel.source_entity_id
                                };
                                if other != u {
                                    *neighbor_counts.entry(other).or_default() += 1;
                                }
                            }
                            for (neighbor, edge_count) in neighbor_counts {
                                if let Some(cands) =
                                    remotes.entity_by_uuid.get(&(local.env_key, neighbor))
                                {
                                    for &r_idx in cands {
                                        let remote = &indexed[r_idx];
                                        if remote.target_id != local.target_id
                                            && accept_pair(
                                                local,
                                                remote,
                                                &local_ids,
                                                &mut seen_internal,
                                            )
                                        {
                                            low += edge_count;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            OntologyTargetKind::Relationship => {
                if let Some(cands) = remotes.rel_by_target.get(&(local.env_key, local.target_id)) {
                    for &r_idx in cands {
                        if accept_pair(local, &indexed[r_idx], &local_ids, &mut seen_internal) {
                            high += 1;
                        }
                    }
                }
                if let Some((src, dst)) = local.rel_endpoints {
                    for ep in [Some(src), (dst != src).then_some(dst)]
                        .into_iter()
                        .flatten()
                    {
                        if let Some(cands) = remotes.entity_by_uuid.get(&(local.env_key, ep)) {
                            for &r_idx in cands {
                                if accept_pair(
                                    local,
                                    &indexed[r_idx],
                                    &local_ids,
                                    &mut seen_internal,
                                ) {
                                    medium += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let conflict_count = high + medium + low;
    ChangeSummary {
        recorded: true,
        skipped: false,
        entity_count: unique_entities.len(),
        relationship_count: unique_relationships.len(),
        direct_count,
        inherited_count,
        conflict_count,
        high_conflict_count: high,
        medium_conflict_count: medium,
        low_conflict_count: low,
        drifted_count,
        missing_or_deleted_count,
        has_conflicts: conflict_count > 0,
    }
}

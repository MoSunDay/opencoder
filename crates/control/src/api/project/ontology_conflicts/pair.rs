//! Pairwise conflict classification and deterministic ordering.

use super::resolve::ContextIndex;
use super::{
    ConflictKind, ConflictScopeRelation, ConflictSeverity, ConflictSide, ConnectingRelationship,
    OntologyConflict,
};
use opencoder_store::project::{
    OntologyChangeAction, OntologyChangeScope, OntologyTargetKind, ProjectOntologyChange,
};
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct NormalizedItem {
    pub change_id: Option<String>,
    pub scope_type: Option<OntologyChangeScope>,
    pub scope_id: Option<String>,
    pub scope_title: String,
    pub goal_id: Option<String>,
    pub goal_title: Option<String>,
    pub archived: bool,
    pub env_key: String,
    pub target_kind: OntologyTargetKind,
    pub target_id: String,
    pub action: OntologyChangeAction,
    pub note: String,
}

pub(super) fn item_from_change(
    ctx: &ContextIndex<'_>,
    change: &ProjectOntologyChange,
) -> Option<NormalizedItem> {
    let header = ctx.scope_header(change.scope_type, &change.scope_id)?;
    Some(NormalizedItem {
        change_id: Some(change.id.clone()),
        scope_type: Some(change.scope_type),
        scope_id: Some(change.scope_id.clone()),
        scope_title: header.title,
        goal_id: header.goal_id,
        goal_title: header.goal_title,
        archived: header.archived,
        env_key: change.env_key.clone(),
        target_kind: change.target_kind,
        target_id: change.target_id.clone(),
        action: change.action,
        note: change.note.clone(),
    })
}

fn to_side(ctx: &ContextIndex<'_>, item: &NormalizedItem) -> ConflictSide {
    let (target_name, target_type_name) =
        ctx.target_label(&item.env_key, item.target_kind, &item.target_id);
    ConflictSide {
        scope_type: item.scope_type,
        scope_id: item.scope_id.clone(),
        scope_title: item.scope_title.clone(),
        goal_id: item.goal_id.clone(),
        goal_title: item.goal_title.clone(),
        archived: item.archived,
        target_kind: item.target_kind,
        target_id: item.target_id.clone(),
        target_name,
        target_type_name,
        action: item.action,
        note: item.note.clone(),
        change_id: item.change_id.clone(),
    }
}

/// Determine whether two items belong to distinct conflicting scopes and classify
/// the conflict as `CrossProject` vs `IntraProject`.
pub(super) fn conflict_relation(
    a: &NormalizedItem,
    b: &NormalizedItem,
) -> Option<ConflictScopeRelation> {
    if a.scope_type.is_some()
        && a.scope_type == b.scope_type
        && a.scope_id.is_some()
        && a.scope_id == b.scope_id
    {
        return None;
    }
    let parent_child = match (a.scope_type, b.scope_type) {
        (Some(OntologyChangeScope::Project), Some(OntologyChangeScope::Initiative)) => {
            a.scope_id.is_some() && a.scope_id == b.goal_id
        }
        (Some(OntologyChangeScope::Initiative), Some(OntologyChangeScope::Project)) => {
            b.scope_id.is_some() && b.scope_id == a.goal_id
        }
        _ => false,
    };
    if parent_child {
        return None;
    }
    if a.goal_id.is_some() && a.goal_id == b.goal_id {
        Some(ConflictScopeRelation::IntraProject)
    } else {
        Some(ConflictScopeRelation::CrossProject)
    }
}

fn kind_code(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::EntityOverlap => "eo",
        ConflictKind::RelationshipOverlap => "ro",
        ConflictKind::EntityRelationshipCoupling => "erc",
        ConflictKind::AdjacentDependency => "adj",
    }
}

fn build_conflict(
    ctx: &ContextIndex<'_>,
    kind: ConflictKind,
    severity: ConflictSeverity,
    relation_scope: ConflictScopeRelation,
    local: &NormalizedItem,
    remote: &NormalizedItem,
    via: Option<ConnectingRelationship>,
) -> OntologyConflict {
    let local_side = to_side(ctx, local);
    let remote_side = to_side(ctx, remote);
    let local_label = local_side
        .target_name
        .as_deref()
        .unwrap_or(local_side.target_id.as_str());
    let remote_label = remote_side
        .target_name
        .as_deref()
        .unwrap_or(remote_side.target_id.as_str());
    let summary = match kind {
        ConflictKind::EntityOverlap => format!("同一实体「{local_label}」存在并发变更"),
        ConflictKind::RelationshipOverlap => format!("同一关系「{local_label}」存在并发变更"),
        ConflictKind::EntityRelationshipCoupling => {
            format!("实体与关联关系端点耦合变更：「{local_label}」↔「{remote_label}」")
        }
        ConflictKind::AdjacentDependency => {
            let rel_name = via
                .as_ref()
                .and_then(|v| v.relationship_type_name.as_deref())
                .unwrap_or("关联");
            format!("相邻本体实体存在「{rel_name}」依赖波及：「{local_label}」↔「{remote_label}」")
        }
    };
    let id = format!(
        "{}:{}:{}:{}:{}",
        kind_code(kind),
        local.env_key,
        local
            .change_id
            .as_deref()
            .unwrap_or(local.target_id.as_str()),
        remote
            .change_id
            .as_deref()
            .unwrap_or(remote.target_id.as_str()),
        via.as_ref().map(|v| v.id.as_str()).unwrap_or("-")
    );
    OntologyConflict {
        id,
        env_key: local.env_key.clone(),
        kind,
        severity,
        relation_scope,
        summary,
        local: local_side,
        remote: remote_side,
        via_relationship: via,
    }
}

pub(super) fn detect_pair(
    ctx: &ContextIndex<'_>,
    local: &NormalizedItem,
    remote: &NormalizedItem,
    include_adjacent: bool,
) -> Vec<OntologyConflict> {
    if local.env_key != remote.env_key {
        return vec![];
    }
    let Some(relation_scope) = conflict_relation(local, remote) else {
        return vec![];
    };
    match (local.target_kind, remote.target_kind) {
        (OntologyTargetKind::Entity, OntologyTargetKind::Entity) => {
            if local.target_id == remote.target_id {
                return vec![build_conflict(
                    ctx,
                    ConflictKind::EntityOverlap,
                    ConflictSeverity::High,
                    relation_scope,
                    local,
                    remote,
                    None,
                )];
            }
            if !include_adjacent {
                return vec![];
            }
            ctx.semantic_connections(&local.env_key, &local.target_id, &remote.target_id)
                .into_iter()
                .map(|via| {
                    build_conflict(
                        ctx,
                        ConflictKind::AdjacentDependency,
                        ConflictSeverity::Low,
                        relation_scope,
                        local,
                        remote,
                        Some(via),
                    )
                })
                .collect()
        }
        (OntologyTargetKind::Relationship, OntologyTargetKind::Relationship) => {
            if local.target_id == remote.target_id {
                vec![build_conflict(
                    ctx,
                    ConflictKind::RelationshipOverlap,
                    ConflictSeverity::High,
                    relation_scope,
                    local,
                    remote,
                    None,
                )]
            } else {
                vec![]
            }
        }
        (OntologyTargetKind::Entity, OntologyTargetKind::Relationship) => {
            let coupled = Uuid::parse_str(&local.target_id)
                .ok()
                .zip(ctx.relationship_endpoints(&remote.env_key, &remote.target_id))
                .is_some_and(|(entity, (src, dst))| entity == src || entity == dst);
            if coupled {
                vec![build_conflict(
                    ctx,
                    ConflictKind::EntityRelationshipCoupling,
                    ConflictSeverity::Medium,
                    relation_scope,
                    local,
                    remote,
                    None,
                )]
            } else {
                vec![]
            }
        }
        (OntologyTargetKind::Relationship, OntologyTargetKind::Entity) => {
            let coupled = Uuid::parse_str(&remote.target_id)
                .ok()
                .zip(ctx.relationship_endpoints(&local.env_key, &local.target_id))
                .is_some_and(|(entity, (src, dst))| entity == src || entity == dst);
            if coupled {
                vec![build_conflict(
                    ctx,
                    ConflictKind::EntityRelationshipCoupling,
                    ConflictSeverity::Medium,
                    relation_scope,
                    local,
                    remote,
                    None,
                )]
            } else {
                vec![]
            }
        }
    }
}

pub(super) fn sort_conflicts(conflicts: &mut [OntologyConflict]) {
    conflicts.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.relation_scope.cmp(&b.relation_scope))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.env_key.cmp(&b.env_key))
            .then_with(|| a.id.cmp(&b.id))
    });
}

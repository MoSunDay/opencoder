//! Pure snapshot indexing, entity/relationship enrichment, and scope context resolution.

use super::{
    ConnectingRelationship, EnrichedEntityChange, EnrichedRelationshipChange, ResolvedEntity,
    ResolvedRelationship, ScopeHeader,
};
use opencoder_ontology::{
    Entity, EntityType, OntologyInspectSnapshot, Relationship, RelationshipType,
};
use opencoder_store::project::{OntologyChangeScope, OntologyTargetKind, ProjectOntologyChange};
use opencoder_store::{ProjectGoalRecord, ProjectGoalStatus, ProjectInitiativeRecord};
use std::collections::HashMap;
use uuid::Uuid;

pub(super) struct EnvIndex<'a> {
    pub entity_types: HashMap<Uuid, &'a EntityType>,
    pub relationship_types: HashMap<Uuid, &'a RelationshipType>,
    pub entities: HashMap<Uuid, &'a Entity>,
    pub relationships: HashMap<Uuid, &'a Relationship>,
    /// Active non-directory relationships indexed by each endpoint entity UUID.
    pub semantic_edges: HashMap<Uuid, Vec<&'a Relationship>>,
}

pub(super) struct ContextIndex<'a> {
    pub goals: HashMap<&'a str, &'a ProjectGoalRecord>,
    pub initiatives: HashMap<&'a str, &'a ProjectInitiativeRecord>,
    pub child_initiatives: HashMap<&'a str, Vec<&'a ProjectInitiativeRecord>>,
    pub envs: HashMap<&'a str, EnvIndex<'a>>,
    pub ontology_available: bool,
}

fn empty_entity(status: &str) -> ResolvedEntity {
    ResolvedEntity {
        status: status.into(),
        ..Default::default()
    }
}

fn empty_relationship(status: &str) -> ResolvedRelationship {
    ResolvedRelationship {
        status: status.into(),
        ..Default::default()
    }
}

impl<'a> ContextIndex<'a> {
    pub(super) fn build<S: std::borrow::Borrow<OntologyInspectSnapshot>>(
        goals: &'a [ProjectGoalRecord],
        initiatives: &'a [ProjectInitiativeRecord],
        snapshots: &'a HashMap<String, S>,
        ontology_available: bool,
    ) -> Self {
        let goals_map: HashMap<&str, &ProjectGoalRecord> =
            goals.iter().map(|g| (g.id.as_str(), g)).collect();
        let initiatives_map: HashMap<&str, &ProjectInitiativeRecord> =
            initiatives.iter().map(|i| (i.id.as_str(), i)).collect();
        let mut child_initiatives: HashMap<&str, Vec<&ProjectInitiativeRecord>> = HashMap::new();
        for init in initiatives {
            if let Some(goal_id) = init.goal_id.as_deref() {
                if goals_map.contains_key(goal_id) {
                    child_initiatives.entry(goal_id).or_default().push(init);
                }
            }
        }
        let envs = snapshots
            .iter()
            .map(|(k, snap)| (k.as_str(), build_env_index(snap.borrow())))
            .collect();
        Self {
            goals: goals_map,
            initiatives: initiatives_map,
            child_initiatives,
            envs,
            ontology_available,
        }
    }

    pub(super) fn scope_header(
        &self,
        scope_type: OntologyChangeScope,
        scope_id: &str,
    ) -> Option<ScopeHeader> {
        match scope_type {
            OntologyChangeScope::Project => {
                let goal = self.goals.get(scope_id)?;
                Some(ScopeHeader {
                    scope_type,
                    scope_id: goal.id.clone(),
                    title: goal.title.clone(),
                    status: Some(goal.status),
                    goal_id: Some(goal.id.clone()),
                    goal_title: Some(goal.title.clone()),
                    archived: goal.status == ProjectGoalStatus::Archived,
                })
            }
            OntologyChangeScope::Initiative => {
                let init = self.initiatives.get(scope_id)?;
                let parent = init
                    .goal_id
                    .as_deref()
                    .and_then(|gid| self.goals.get(gid))
                    .copied();
                Some(ScopeHeader {
                    scope_type,
                    scope_id: init.id.clone(),
                    title: init.title.clone(),
                    status: None,
                    goal_id: parent.map(|g| g.id.clone()),
                    goal_title: parent.map(|g| g.title.clone()),
                    archived: parent.is_some_and(|g| g.status == ProjectGoalStatus::Archived),
                })
            }
        }
    }

    pub(super) fn resolve_entity(
        &self,
        env_key: &str,
        target_id: &str,
        recorded_revision: Option<i64>,
    ) -> ResolvedEntity {
        let Some(env) = self.envs.get(env_key) else {
            return empty_entity(if self.ontology_available {
                "missing"
            } else {
                "unavailable"
            });
        };
        let Some(entity) = Uuid::parse_str(target_id)
            .ok()
            .and_then(|uuid| env.entities.get(&uuid))
            .copied()
        else {
            return empty_entity("missing");
        };
        let type_name = env
            .entity_types
            .get(&entity.entity_type_id)
            .map(|t| t.name.clone());
        let data_level = serde_json::to_value(entity.data_level)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned));
        ResolvedEntity {
            status: if entity.is_deleted {
                "deleted".into()
            } else {
                "active".into()
            },
            name: Some(entity.name.clone()),
            description: Some(entity.description.clone()),
            entity_type_id: Some(entity.entity_type_id.to_string()),
            entity_type_name: type_name,
            data_level,
            current_revision: Some(entity.revision),
            is_deleted: Some(entity.is_deleted),
            revision_drifted: recorded_revision.is_some_and(|rev| rev != entity.revision),
        }
    }

    pub(super) fn resolve_relationship(
        &self,
        env_key: &str,
        target_id: &str,
        recorded_revision: Option<i64>,
    ) -> ResolvedRelationship {
        let Some(env) = self.envs.get(env_key) else {
            return empty_relationship(if self.ontology_available {
                "missing"
            } else {
                "unavailable"
            });
        };
        let Some(rel) = Uuid::parse_str(target_id)
            .ok()
            .and_then(|uuid| env.relationships.get(&uuid))
            .copied()
        else {
            return empty_relationship("missing");
        };
        let rel_type = env
            .relationship_types
            .get(&rel.relationship_type_id)
            .copied();
        let src_name = env
            .entities
            .get(&rel.source_entity_id)
            .map(|e| e.name.clone());
        let dst_name = env
            .entities
            .get(&rel.target_entity_id)
            .map(|e| e.name.clone());
        ResolvedRelationship {
            status: if rel.is_deleted {
                "deleted".into()
            } else {
                "active".into()
            },
            relationship_type_id: Some(rel.relationship_type_id.to_string()),
            relationship_type_name: rel_type.map(|t| t.name.clone()),
            is_directory_membership: rel_type.map(|t| t.is_directory_membership),
            source_entity_id: Some(rel.source_entity_id.to_string()),
            source_entity_name: src_name,
            target_entity_id: Some(rel.target_entity_id.to_string()),
            target_entity_name: dst_name,
            description: Some(rel.description.clone()),
            current_revision: Some(rel.revision),
            is_deleted: Some(rel.is_deleted),
            is_pinned: Some(rel.is_pinned),
            revision_drifted: recorded_revision.is_some_and(|rev| rev != rel.revision),
        }
    }

    pub(super) fn target_label(
        &self,
        env_key: &str,
        kind: OntologyTargetKind,
        target_id: &str,
    ) -> (Option<String>, Option<String>) {
        match kind {
            OntologyTargetKind::Entity => {
                let res = self.resolve_entity(env_key, target_id, None);
                (res.name, res.entity_type_name)
            }
            OntologyTargetKind::Relationship => {
                let res = self.resolve_relationship(env_key, target_id, None);
                let label = match (&res.source_entity_name, &res.target_entity_name) {
                    (Some(s), Some(t)) => Some(format!("{s} → {t}")),
                    _ => res.description.filter(|d| !d.is_empty()),
                };
                (label, res.relationship_type_name)
            }
        }
    }

    pub(super) fn relationship_endpoints(
        &self,
        env_key: &str,
        rel_id: &str,
    ) -> Option<(Uuid, Uuid)> {
        let env = self.envs.get(env_key)?;
        let uuid = Uuid::parse_str(rel_id).ok()?;
        let rel = env.relationships.get(&uuid)?;
        Some((rel.source_entity_id, rel.target_entity_id))
    }

    pub(super) fn semantic_connections(
        &self,
        env_key: &str,
        entity_a: &str,
        entity_b: &str,
    ) -> Vec<ConnectingRelationship> {
        let Some(env) = self.envs.get(env_key) else {
            return vec![];
        };
        let (Ok(a), Ok(b)) = (Uuid::parse_str(entity_a), Uuid::parse_str(entity_b)) else {
            return vec![];
        };
        if a == b {
            return vec![];
        }
        let Some(edges) = env.semantic_edges.get(&a) else {
            return vec![];
        };
        let mut found: Vec<ConnectingRelationship> = edges
            .iter()
            .filter(|rel| {
                (rel.source_entity_id == a && rel.target_entity_id == b)
                    || (rel.source_entity_id == b && rel.target_entity_id == a)
            })
            .map(|rel| ConnectingRelationship {
                id: rel.id.to_string(),
                relationship_type_id: rel.relationship_type_id.to_string(),
                relationship_type_name: env
                    .relationship_types
                    .get(&rel.relationship_type_id)
                    .map(|t| t.name.clone()),
                source_entity_id: rel.source_entity_id.to_string(),
                source_entity_name: env
                    .entities
                    .get(&rel.source_entity_id)
                    .map(|e| e.name.clone()),
                target_entity_id: rel.target_entity_id.to_string(),
                target_entity_name: env
                    .entities
                    .get(&rel.target_entity_id)
                    .map(|e| e.name.clone()),
                description: rel.description.clone(),
            })
            .collect();
        found.sort_by(|x, y| x.id.cmp(&y.id));
        found
    }

    pub(super) fn enrich_entity(
        &self,
        change: &ProjectOntologyChange,
        direct: bool,
    ) -> EnrichedEntityChange {
        let header = self.scope_header(change.scope_type, &change.scope_id);
        let resolved =
            self.resolve_entity(&change.env_key, &change.target_id, change.recorded_revision);
        EnrichedEntityChange {
            change: change.clone(),
            source_title: header
                .as_ref()
                .map(|h| h.title.clone())
                .unwrap_or_else(|| change.scope_id.clone()),
            goal_id: header.as_ref().and_then(|h| h.goal_id.clone()),
            goal_title: header.and_then(|h| h.goal_title),
            direct,
            resolved,
        }
    }

    pub(super) fn enrich_relationship(
        &self,
        change: &ProjectOntologyChange,
        direct: bool,
    ) -> EnrichedRelationshipChange {
        let header = self.scope_header(change.scope_type, &change.scope_id);
        let resolved =
            self.resolve_relationship(&change.env_key, &change.target_id, change.recorded_revision);
        EnrichedRelationshipChange {
            change: change.clone(),
            source_title: header
                .as_ref()
                .map(|h| h.title.clone())
                .unwrap_or_else(|| change.scope_id.clone()),
            goal_id: header.as_ref().and_then(|h| h.goal_id.clone()),
            goal_title: header.and_then(|h| h.goal_title),
            direct,
            resolved,
        }
    }
}

fn build_env_index(snap: &OntologyInspectSnapshot) -> EnvIndex<'_> {
    let entity_types: HashMap<Uuid, &EntityType> =
        snap.entity_types.iter().map(|t| (t.id, t)).collect();
    let relationship_types: HashMap<Uuid, &RelationshipType> =
        snap.relationship_types.iter().map(|t| (t.id, t)).collect();
    let entities: HashMap<Uuid, &Entity> = snap.entities.iter().map(|e| (e.id, e)).collect();
    let relationships: HashMap<Uuid, &Relationship> =
        snap.relationships.iter().map(|r| (r.id, r)).collect();
    let mut semantic_edges: HashMap<Uuid, Vec<&Relationship>> = HashMap::new();
    for rel in &snap.relationships {
        if rel.is_deleted {
            continue;
        }
        let is_dir = relationship_types
            .get(&rel.relationship_type_id)
            .is_some_and(|t| t.is_directory_membership || t.is_deleted);
        if is_dir {
            continue;
        }
        let src_active = entities
            .get(&rel.source_entity_id)
            .is_some_and(|e| !e.is_deleted);
        let dst_active = entities
            .get(&rel.target_entity_id)
            .is_some_and(|e| !e.is_deleted);
        if !src_active || !dst_active {
            continue;
        }
        semantic_edges
            .entry(rel.source_entity_id)
            .or_default()
            .push(rel);
        if rel.target_entity_id != rel.source_entity_id {
            semantic_edges
                .entry(rel.target_entity_id)
                .or_default()
                .push(rel);
        }
    }
    EnvIndex {
        entity_types,
        relationship_types,
        entities,
        relationships,
        semantic_edges,
    }
}

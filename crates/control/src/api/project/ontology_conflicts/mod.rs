//! Pure-functional enrichment and multi-dimensional Ontology conflict detection
//! for Server Project goals and initiatives.

mod overview_index;
mod pair;
mod reports;
mod resolve;
#[cfg(test)]
mod tests;

use opencoder_ontology::OntologyInspectSnapshot;
use opencoder_store::project::{
    OntologyChangeAction, OntologyChangeScope, OntologyTargetKind, ProjectOntologyChange,
    ProjectOntologySkip,
};
use opencoder_store::{ProjectGoalRecord, ProjectGoalStatus, ProjectInitiativeRecord};
use serde::Serialize;
use std::collections::HashMap;

pub use reports::{
    build_global_conflicts, build_overview_summaries, build_scope_report, check_proposed_changes,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    EntityOverlap,
    RelationshipOverlap,
    EntityRelationshipCoupling,
    AdjacentDependency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictSeverity {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictScopeRelation {
    CrossProject,
    IntraProject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConflictOptions {
    pub include_archived: bool,
    pub include_adjacent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedChange {
    pub env_key: String,
    pub target_kind: OntologyTargetKind,
    pub target_id: String,
    pub action: OntologyChangeAction,
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ChangeSummary {
    pub recorded: bool,
    pub skipped: bool,
    pub entity_count: usize,
    pub relationship_count: usize,
    pub direct_count: usize,
    pub inherited_count: usize,
    pub conflict_count: usize,
    pub high_conflict_count: usize,
    pub medium_conflict_count: usize,
    pub low_conflict_count: usize,
    pub drifted_count: usize,
    pub missing_or_deleted_count: usize,
    pub has_conflicts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopeHeader {
    pub scope_type: OntologyChangeScope,
    pub scope_id: String,
    pub title: String,
    pub status: Option<ProjectGoalStatus>,
    pub goal_id: Option<String>,
    pub goal_title: Option<String>,
    pub archived: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ResolvedEntity {
    pub status: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub entity_type_id: Option<String>,
    pub entity_type_name: Option<String>,
    pub data_level: Option<String>,
    pub current_revision: Option<i64>,
    pub is_deleted: Option<bool>,
    pub revision_drifted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ResolvedRelationship {
    pub status: String,
    pub relationship_type_id: Option<String>,
    pub relationship_type_name: Option<String>,
    pub is_directory_membership: Option<bool>,
    pub source_entity_id: Option<String>,
    pub source_entity_name: Option<String>,
    pub target_entity_id: Option<String>,
    pub target_entity_name: Option<String>,
    pub description: Option<String>,
    pub current_revision: Option<i64>,
    pub is_deleted: Option<bool>,
    pub is_pinned: Option<bool>,
    pub revision_drifted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnrichedEntityChange {
    pub change: ProjectOntologyChange,
    pub source_title: String,
    pub goal_id: Option<String>,
    pub goal_title: Option<String>,
    pub direct: bool,
    pub resolved: ResolvedEntity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnrichedRelationshipChange {
    pub change: ProjectOntologyChange,
    pub source_title: String,
    pub goal_id: Option<String>,
    pub goal_title: Option<String>,
    pub direct: bool,
    pub resolved: ResolvedRelationship,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictSide {
    pub scope_type: Option<OntologyChangeScope>,
    pub scope_id: Option<String>,
    pub scope_title: String,
    pub goal_id: Option<String>,
    pub goal_title: Option<String>,
    pub archived: bool,
    pub target_kind: OntologyTargetKind,
    pub target_id: String,
    pub target_name: Option<String>,
    pub target_type_name: Option<String>,
    pub action: OntologyChangeAction,
    pub note: String,
    pub change_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectingRelationship {
    pub id: String,
    pub relationship_type_id: String,
    pub relationship_type_name: Option<String>,
    pub source_entity_id: String,
    pub source_entity_name: Option<String>,
    pub target_entity_id: String,
    pub target_entity_name: Option<String>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OntologyConflict {
    pub id: String,
    pub env_key: String,
    pub kind: ConflictKind,
    pub severity: ConflictSeverity,
    pub relation_scope: ConflictScopeRelation,
    pub summary: String,
    pub local: ConflictSide,
    pub remote: ConflictSide,
    pub via_relationship: Option<ConnectingRelationship>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopeOntologyReport {
    pub scope: ScopeHeader,
    pub recorded: bool,
    pub skipped: bool,
    pub skip_note: String,
    pub ontology_available: bool,
    pub summary: ChangeSummary,
    pub entities: Vec<EnrichedEntityChange>,
    pub relationships: Vec<EnrichedRelationshipChange>,
    pub conflicts: Vec<OntologyConflict>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GlobalConflictSummary {
    pub recorded_projects: usize,
    pub recorded_initiatives: usize,
    pub total_entities: usize,
    pub total_relationships: usize,
    pub total_conflicts: usize,
    pub high_conflicts: usize,
    pub medium_conflicts: usize,
    pub low_conflicts: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GlobalConflictsReport {
    pub ontology_available: bool,
    pub summary: GlobalConflictSummary,
    pub conflicts: Vec<OntologyConflict>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverviewSummaries {
    pub goals: HashMap<String, ChangeSummary>,
    pub initiatives: HashMap<String, ChangeSummary>,
}

pub struct AnalysisInput<'a, S = OntologyInspectSnapshot> {
    pub goals: &'a [ProjectGoalRecord],
    pub initiatives: &'a [ProjectInitiativeRecord],
    pub changes: &'a [ProjectOntologyChange],
    pub skips: &'a [ProjectOntologySkip],
    pub snapshots: &'a HashMap<String, S>,
    pub ontology_available: bool,
    pub options: ConflictOptions,
}

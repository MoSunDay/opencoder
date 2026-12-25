//! Global conflict list and dry-run preflight conflict check HTTP handlers.

use super::{default_true, load_snapshots, ChangeItemInput};
use crate::api::project::ontology_conflicts::{
    build_global_conflicts, check_proposed_changes, AnalysisInput, ConflictOptions, ProposedChange,
};
use crate::api::{error_400, error_500, response};
use crate::AppState;
use axum::{
    extract::{Query, State},
    response::Response,
    Json,
};
use opencoder_core::fleet::RpcReply;
use opencoder_store::project::{
    ontology_changes::{normalize_env_key, normalize_note, normalize_target_id},
    OntologyChangeScope,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Deserialize)]
pub struct GlobalConflictQuery {
    pub goal_id: Option<String>,
    pub initiative_id: Option<String>,
    pub env_key: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default = "default_true")]
    pub include_adjacent: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreflightBody {
    pub env_key: Option<String>,
    pub exclude_scope_type: Option<OntologyChangeScope>,
    pub exclude_scope_id: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default = "default_true")]
    pub include_adjacent: bool,
    pub items: Vec<ChangeItemInput>,
}

pub async fn list_conflicts(
    State(state): State<Arc<AppState>>,
    Query(query): Query<GlobalConflictQuery>,
) -> Response {
    let env_filter = match query.env_key.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match normalize_env_key(Some(raw)) {
            Ok(key) => Some(key),
            Err(err) => return error_400(err.to_string()),
        },
        _ => None,
    };
    let ((goals, initiatives), changes) = match tokio::try_join!(
        state.ontology_snapshot_cache.load_project_scopes(&state),
        async {
            state
                .projects
                .list_ontology_changes(None)
                .await
                .map_err(|err| err.to_string())
        },
    ) {
        Ok(tuple) => tuple,
        Err(err) => return error_500(err),
    };
    let (snapshots, ontology_available) = match load_snapshots(&state, &changes, &[]).await {
        Ok(res) => res,
        Err(err) => return error_500(format!("ontology snapshot failed: {err}")),
    };
    let input = AnalysisInput {
        goals: &goals,
        initiatives: &initiatives,
        changes: &changes,
        skips: &[],
        snapshots: &snapshots,
        ontology_available,
        options: ConflictOptions {
            include_archived: query.include_archived,
            include_adjacent: query.include_adjacent,
        },
    };
    let report = build_global_conflicts(
        &input,
        query.goal_id.as_deref(),
        query.initiative_id.as_deref(),
        env_filter.as_deref(),
    );
    response(RpcReply::ok(json!(report)))
}

pub async fn check_conflicts(
    State(state): State<Arc<AppState>>,
    Json(body): Json<PreflightBody>,
) -> Response {
    if body.items.is_empty() {
        return error_400("at least one item is required for conflict check");
    }
    let default_env = match normalize_env_key(body.env_key.as_deref()) {
        Ok(key) => key,
        Err(err) => return error_400(err.to_string()),
    };
    let mut proposed = Vec::with_capacity(body.items.len());
    let mut extra_envs = Vec::new();
    for item in body.items {
        let env_key = match normalize_env_key(item.env_key.as_deref().or(Some(&default_env))) {
            Ok(key) => key,
            Err(err) => return error_400(err.to_string()),
        };
        let target_id = match normalize_target_id(&item.target_id) {
            Ok(id) => id,
            Err(err) => return error_400(err.to_string()),
        };
        let note = match normalize_note(&item.note) {
            Ok(n) => n,
            Err(err) => return error_400(err.to_string()),
        };
        extra_envs.push(env_key.clone());
        proposed.push(ProposedChange {
            env_key,
            target_kind: item.target_kind,
            target_id,
            action: item.action,
            note,
        });
    }
    let exclude = match (body.exclude_scope_type, body.exclude_scope_id.as_deref()) {
        (Some(kind), Some(id)) if !id.trim().is_empty() => Some((kind, id.trim())),
        (None, None) => None,
        _ => return error_400("exclude_scope_type and exclude_scope_id must be provided together"),
    };
    let ((goals, initiatives), changes) = match tokio::try_join!(
        state.ontology_snapshot_cache.load_project_scopes(&state),
        async {
            state
                .projects
                .list_ontology_changes(None)
                .await
                .map_err(|err| err.to_string())
        },
    ) {
        Ok(tuple) => tuple,
        Err(err) => return error_500(err),
    };
    let (snapshots, ontology_available) = match load_snapshots(&state, &changes, &extra_envs).await
    {
        Ok(res) => res,
        Err(err) => return error_500(format!("ontology snapshot failed: {err}")),
    };
    let input = AnalysisInput {
        goals: &goals,
        initiatives: &initiatives,
        changes: &changes,
        skips: &[],
        snapshots: &snapshots,
        ontology_available,
        options: ConflictOptions {
            include_archived: body.include_archived,
            include_adjacent: body.include_adjacent,
        },
    };
    let report = check_proposed_changes(&input, exclude, &proposed);
    response(RpcReply::ok(json!(report)))
}

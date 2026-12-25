//! HTTP handlers for Project/Initiative Ontology change links and overview summaries.

mod conflicts_api;
mod overview;
pub mod snapshot_cache;

use super::ontology_conflicts::{build_scope_report, AnalysisInput, ConflictOptions};
use crate::api::{error_400, error_404, error_409, error_500, response};
use crate::AppState;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use opencoder_core::{fleet::RpcReply, identity::Identity, message::now_ms};
use opencoder_ontology::{AppError as OntologyError, OntologyInspectSnapshot};
use opencoder_store::project::{
    ontology_changes::{normalize_env_key, validate_batch},
    NewOntologyChange, OntologyChangeAction, OntologyChangeError, OntologyChangeScope,
    OntologyTargetKind, ProjectOntologyChange,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use uuid::Uuid;

pub use conflicts_api::{check_conflicts, list_conflicts};
pub use overview::{attach_overview_summaries, attach_overview_summaries_with_records};
pub use snapshot_cache::OntologySnapshotCache;

pub(super) fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct ConflictQuery {
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default = "default_true")]
    pub include_adjacent: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeItemInput {
    pub env_key: Option<String>,
    pub target_kind: OntologyTargetKind,
    pub target_id: String,
    pub action: OntologyChangeAction,
    #[serde(default)]
    pub note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusBody {
    pub skipped: bool,
    #[serde(default)]
    pub note: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum RecordBody {
    Batch {
        env_key: Option<String>,
        #[serde(default)]
        replace: bool,
        items: Vec<ChangeItemInput>,
    },
    Single(ChangeItemInput),
}

fn error_503(msg: impl Into<String>) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"ok": false, "error": msg.into()})),
    )
        .into_response()
}

pub(super) async fn load_snapshots(
    state: &AppState,
    changes: &[ProjectOntologyChange],
    extra_envs: &[String],
) -> Result<(HashMap<String, Arc<OntologyInspectSnapshot>>, bool), String> {
    let mut env_keys: BTreeSet<String> = changes.iter().map(|c| c.env_key.clone()).collect();
    for env in extra_envs {
        env_keys.insert(env.clone());
    }
    state
        .ontology_snapshot_cache
        .load_for_state(state, env_keys)
        .await
}

async fn read_scope(
    state: &AppState,
    scope_type: OntologyChangeScope,
    scope_id: &str,
    options: ConflictOptions,
) -> Response {
    let ((goals, initiatives), changes, skips) = match tokio::try_join!(
        state.ontology_snapshot_cache.load_project_scopes(state),
        async {
            state
                .projects
                .list_ontology_changes(None)
                .await
                .map_err(|err| err.to_string())
        },
        async {
            state
                .projects
                .list_ontology_skips(Some((scope_type, scope_id)))
                .await
                .map_err(|err| err.to_string())
        },
    ) {
        Ok(tuple) => tuple,
        Err(err) => return error_500(err),
    };
    let (snapshots, ontology_available) = match load_snapshots(state, &changes, &[]).await {
        Ok(res) => res,
        Err(err) => return error_500(format!("ontology snapshot failed: {err}")),
    };
    let input = AnalysisInput {
        goals: &goals,
        initiatives: &initiatives,
        changes: &changes,
        skips: &skips,
        snapshots: &snapshots,
        ontology_available,
        options,
    };
    match build_scope_report(&input, scope_type, scope_id) {
        Some(report) => response(RpcReply::ok(json!(report))),
        None => error_404(match scope_type {
            OntologyChangeScope::Project => "project not found",
            OntologyChangeScope::Initiative => "initiative not found",
        }),
    }
}

async fn record_scope(
    state: &AppState,
    scope_type: OntologyChangeScope,
    scope_id: &str,
    actor: Option<String>,
    body: RecordBody,
) -> Response {
    let Some(ontology) = state.ontology.as_ref() else {
        return error_503("ontology service is not enabled on this server");
    };
    let (default_env, replace, raw_items) = match body {
        RecordBody::Batch {
            env_key,
            replace,
            items,
        } => (env_key, replace, items),
        RecordBody::Single(item) => (None, false, vec![item]),
    };
    let default_env = match normalize_env_key(default_env.as_deref()) {
        Ok(key) => key,
        Err(err) => return error_400(err.to_string()),
    };

    let mut staged = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let env_key = match normalize_env_key(item.env_key.as_deref().or(Some(&default_env))) {
            Ok(key) => key,
            Err(err) => return error_400(err.to_string()),
        };
        if replace && env_key != default_env {
            return error_400("replace mode requires every entry to use the request env_key");
        }
        staged.push(NewOntologyChange {
            env_key,
            target_kind: item.target_kind,
            target_id: item.target_id,
            action: item.action,
            note: item.note,
            recorded_revision: None,
            recorded_by: actor.clone(),
        });
    }
    let mut normalized = match validate_batch(&staged, replace) {
        Ok(items) => items,
        Err(err) => return error_400(err.to_string()),
    };

    let mut envs_to_load: BTreeSet<String> = normalized.iter().map(|i| i.env_key.clone()).collect();
    if replace {
        envs_to_load.insert(default_env.clone());
    }
    let mut snapshots = HashMap::new();
    for env_key in envs_to_load {
        match ontology.inspect_snapshot(&env_key).await {
            Ok(snap) => {
                snapshots.insert(env_key, snap);
            }
            Err(OntologyError::NotFound) => {
                return error_404(format!("ontology environment not found: {env_key}"));
            }
            Err(err) => return error_500(format!("ontology snapshot failed: {err}")),
        }
    }

    for entry in &mut normalized {
        let snap = &snapshots[&entry.env_key];
        let Ok(uuid) = Uuid::parse_str(&entry.target_id) else {
            return error_400(format!("invalid ontology target_id: {}", entry.target_id));
        };
        let revision = match entry.target_kind {
            OntologyTargetKind::Entity => snap
                .entities
                .iter()
                .find(|e| e.id == uuid)
                .map(|e| e.revision),
            OntologyTargetKind::Relationship => snap
                .relationships
                .iter()
                .find(|r| r.id == uuid)
                .map(|r| r.revision),
        };
        let Some(rev) = revision else {
            return error_404(format!(
                "ontology {} not found in env '{}': {}",
                entry.target_kind.as_str(),
                entry.env_key,
                entry.target_id
            ));
        };
        entry.recorded_revision = Some(rev);
    }

    let replace_env = replace.then_some(default_env.as_str());
    match state
        .projects
        .upsert_ontology_changes(scope_type, scope_id, replace_env, &normalized, now_ms())
        .await
    {
        Ok(Some(_)) => {
            read_scope(
                state,
                scope_type,
                scope_id,
                ConflictOptions {
                    include_archived: false,
                    include_adjacent: true,
                },
            )
            .await
        }
        Ok(None) => error_404(match scope_type {
            OntologyChangeScope::Project => "project not found",
            OntologyChangeScope::Initiative => "initiative not found",
        }),
        Err(err) if err.is::<OntologyChangeError>() => error_400(err.to_string()),
        Err(err) => error_500(err.to_string()),
    }
}

async fn remove_scope_change(
    state: &AppState,
    scope_type: OntologyChangeScope,
    scope_id: &str,
    change_id: &str,
) -> Response {
    match state
        .projects
        .delete_ontology_change(scope_type, scope_id, change_id)
        .await
    {
        Ok(true) => response(RpcReply::ok(json!({"deleted": true, "id": change_id}))),
        Ok(false) => error_404("ontology change record not found"),
        Err(err) => error_500(err.to_string()),
    }
}

pub async fn get_goal_changes(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ConflictQuery>,
) -> Response {
    read_scope(
        &state,
        OntologyChangeScope::Project,
        &id,
        ConflictOptions {
            include_archived: query.include_archived,
            include_adjacent: query.include_adjacent,
        },
    )
    .await
}

pub async fn record_goal_changes(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    identity: Option<Extension<Identity>>,
    Json(body): Json<RecordBody>,
) -> Response {
    record_scope(
        &state,
        OntologyChangeScope::Project,
        &id,
        identity.map(|Extension(i)| i.name),
        body,
    )
    .await
}

pub async fn delete_goal_change(
    State(state): State<Arc<AppState>>,
    Path((id, change_id)): Path<(String, String)>,
) -> Response {
    remove_scope_change(&state, OntologyChangeScope::Project, &id, &change_id).await
}

pub async fn get_initiative_changes(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ConflictQuery>,
) -> Response {
    read_scope(
        &state,
        OntologyChangeScope::Initiative,
        &id,
        ConflictOptions {
            include_archived: query.include_archived,
            include_adjacent: query.include_adjacent,
        },
    )
    .await
}

pub async fn record_initiative_changes(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    identity: Option<Extension<Identity>>,
    Json(body): Json<RecordBody>,
) -> Response {
    record_scope(
        &state,
        OntologyChangeScope::Initiative,
        &id,
        identity.map(|Extension(i)| i.name),
        body,
    )
    .await
}

pub async fn delete_initiative_change(
    State(state): State<Arc<AppState>>,
    Path((id, change_id)): Path<(String, String)>,
) -> Response {
    remove_scope_change(&state, OntologyChangeScope::Initiative, &id, &change_id).await
}

async fn update_scope_status(
    state: &AppState,
    scope_type: OntologyChangeScope,
    scope_id: &str,
    actor: Option<String>,
    body: StatusBody,
) -> Response {
    match state
        .projects
        .set_ontology_skip(
            scope_type,
            scope_id,
            body.skipped,
            &body.note,
            actor.as_deref(),
            now_ms(),
        )
        .await
    {
        Ok(Some(_)) => {
            read_scope(
                state,
                scope_type,
                scope_id,
                ConflictOptions {
                    include_archived: false,
                    include_adjacent: true,
                },
            )
            .await
        }
        Ok(None) => error_404(match scope_type {
            OntologyChangeScope::Project => "project not found",
            OntologyChangeScope::Initiative => "initiative not found",
        }),
        Err(err) => match err.downcast_ref::<OntologyChangeError>() {
            Some(OntologyChangeError::Invalid(msg)) => error_400(msg.clone()),
            Some(OntologyChangeError::Conflict(msg)) => error_409(msg.clone()),
            None => error_500(err.to_string()),
        },
    }
}

pub async fn set_goal_status(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    identity: Option<Extension<Identity>>,
    Json(body): Json<StatusBody>,
) -> Response {
    update_scope_status(
        &state,
        OntologyChangeScope::Project,
        &id,
        identity.map(|Extension(i)| i.name),
        body,
    )
    .await
}

pub async fn set_initiative_status(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    identity: Option<Extension<Identity>>,
    Json(body): Json<StatusBody>,
) -> Response {
    update_scope_status(
        &state,
        OntologyChangeScope::Initiative,
        &id,
        identity.map(|Extension(i)| i.name),
        body,
    )
    .await
}

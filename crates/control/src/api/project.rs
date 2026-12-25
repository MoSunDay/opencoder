use super::{error_400, error_500, response};
use crate::AppState;
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use opencoder_core::fleet::*;
use opencoder_store::project::overview::OverviewViewMode;
use opencoder_store::ProjectExecutorKind;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
pub mod comments;
pub mod details;
pub mod ontology_changes;
pub mod ontology_conflicts;
pub mod overview_cache;
mod routing;
pub(super) use routing::{brain_preresolve, initial_receipt};

#[derive(Debug, Default, Deserialize)]
pub struct OverviewQuery {
    pub view: Option<String>,
}

pub async fn overview(
    State(state): State<Arc<AppState>>,
    Query(query): Query<OverviewQuery>,
    headers: HeaderMap,
) -> Response {
    let mode = match query.view.as_deref() {
        None | Some("full") => OverviewViewMode::Full,
        Some("summary") => OverviewViewMode::Summary,
        Some(_) => return error_400("invalid overview view; expected full or summary"),
    };
    let snap = match state.overview_cache.get_or_load(&state, mode).await {
        Ok(snap) => snap,
        Err(error) => return error_500(error.to_string()),
    };
    if overview_cache::etag_matches(&headers, &snap.etag) {
        return (
            StatusCode::NOT_MODIFIED,
            [
                (header::ETAG, snap.etag),
                (header::CACHE_CONTROL, "no-cache".to_owned()),
                (header::VARY, "Accept-Encoding".to_owned()),
            ],
        )
            .into_response();
    }
    let accept = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let enc = crate::http_perf::negotiate_encoding(accept);
    let payload = snap.payload_for(enc);
    let mut b = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ETAG, snap.etag)
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::VARY, "Accept-Encoding");
    if let Some(val) = enc.header_value() {
        b = b.header(header::CONTENT_ENCODING, val);
    }
    b.body(Body::from(payload))
        .unwrap_or_else(|e| error_500(e.to_string()))
}
pub async fn runs(
    State(state): State<Arc<AppState>>,
    Path(todo): Path<String>,
    Query(query): Query<super::executions::ProjectRunsQuery>,
) -> Response {
    if query.before_version.is_some_and(|version| version <= 0) {
        return error_400("invalid project run cursor");
    }
    let id = format!("project-{todo}");
    match state.fleet.index(&id).await {
        Ok(None) => response(RpcReply::ok(
            json!({"runs":[],"next_version":null,"more":false}),
        )),
        Ok(Some(_)) => {
            let reply =
                super::executions::for_id(&state, &id, |execution| NodeOperation::ProjectRuns {
                    execution,
                    before_version: query.before_version,
                })
                .await;
            // A node that lost the journal (node reprovision / maintenance
            // switch) answers 404 execution-not-found: degrade to an empty
            // page so the replay surface stays usable, same shape as a todo
            // without any index entry.
            if reply.status == 404 && reply.body["error"] == "execution not found" {
                response(RpcReply::ok(
                    json!({"runs":[],"next_version":null,"more":false}),
                ))
            } else {
                response(reply)
            }
        }
        Err(error) => error_500(error.to_string()),
    }
}
pub async fn plan(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Option<Json<Value>>,
) -> Response {
    start(state, id, "plan", body.map(|b| b.0).unwrap_or(json!({}))).await
}
pub async fn execute(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Option<Json<Value>>,
) -> Response {
    start(state, id, "execute", body.map(|b| b.0).unwrap_or(json!({}))).await
}
async fn start(state: Arc<AppState>, todo: String, action: &str, mut input: Value) -> Response {
    if !input.is_object() {
        return error_400("project input must be an object");
    }
    if input.get("run_id").is_some_and(|id| {
        !id.as_str()
            .is_some_and(|id| id.starts_with("prun-") && valid_id(id))
    }) {
        return error_400("invalid project run id");
    }
    if input.get("run_id").is_none() {
        input["run_id"] = json!(format!("prun-{}", ulid::Ulid::new()));
    }
    match initial_receipt(&state, &todo, action, &input).await {
        Ok(Some(reply)) | Err(reply) => return response(reply),
        Ok(None) => {}
    }
    let id = format!("project-{todo}");
    match state.fleet.index(&id).await {
        Ok(Some(index)) => {
            let reply = super::executions::dispatch_command(
                &state,
                &id,
                ExecutionCommand {
                    action: action.into(),
                    input: input.clone(),
                },
            )
            .await;
            if reply.status == 404
                && reply.body["error"] == "execution not found"
                && matches!(
                    index.status,
                    ExecutionStatus::Pending | ExecutionStatus::Error
                )
            {
                submit_start(state, todo, action, input).await
            } else {
                response(reply)
            }
        }
        Ok(None) => submit_start(state, todo, action, input).await,
        Err(e) => error_500(e.to_string()),
    }
}
async fn submit_start(state: Arc<AppState>, todo: String, action: &str, input: Value) -> Response {
    let id = format!("project-{todo}");

    let input = match brain_preresolve(&state, &todo, action, input).await {
        Ok(input) => input,
        Err(reply) => return response(reply),
    };
    let mut request_input = input.clone();
    request_input.as_object_mut().map(|o| o.remove("node_id"));
    request_input["action"] = json!(action);
    response(
        super::executions::submit(
            &state,
            CreateExecution {
                id,
                kind: ExecutionKind::Project,
                target: Some(todo),
                node_id: input["node_id"].as_str().map(str::to_owned),
                input: request_input,
            },
        )
        .await,
    )
}

/// Preserve historical Project records while rejecting retired execution paths.
async fn resolve_brain_executor(
    state: &Arc<AppState>,
    todo: &str,
    action: &str,
    input: Value,
) -> Result<Value, RpcReply> {
    if input.get("brain").is_some_and(|v| !v.is_null()) {
        return Err(RpcReply::error(
            409,
            opencoder_core::brain::layered::LAYERED_MIGRATION,
        ));
    }
    if action == "execute" {
        if let Some(record) = state
            .projects
            .get_todo(todo)
            .await
            .map_err(|e| RpcReply::error(500, format!("load todo {todo}: {e:#}")))?
        {
            if matches!(
                record.executor_kind,
                ProjectExecutorKind::Brain | ProjectExecutorKind::Playbook
            ) {
                return Err(RpcReply::error(
                    409,
                    opencoder_core::brain::layered::LAYERED_MIGRATION,
                ));
            }
        }
    }
    Ok(input)
}

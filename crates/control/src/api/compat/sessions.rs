use crate::{
    api::{executions, response},
    AppState,
};
use axum::{
    extract::{Path, Query, State},
    response::Response,
    Extension, Json,
};
use opencoder_core::{fleet::*, identity::Identity};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Deserialize)]
pub struct NodeQuery {
    node_id: Option<String>,
}
async fn metadata(state: Arc<AppState>, query: NodeQuery, action: &str) -> Response {
    let nodes = state.hub.views().await;
    let node = query.node_id.or_else(|| {
        select_node(
            &nodes,
            ExecutionKind::Operator,
            None,
            opencoder_core::message::now_ms(),
            None,
        )
        .map(|n| n.registration.id.clone())
    });
    let Some(node) = node else {
        return response(RpcReply::error(
            503,
            "no online node for configuration query",
        ));
    };
    response(
        state
            .hub
            .call(
                &node,
                NodeOperation::Maintenance {
                    command: ExecutionCommand {
                        action: action.into(),
                        input: Value::Null,
                    },
                },
            )
            .await,
    )
}
pub async fn models(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NodeQuery>,
) -> Response {
    metadata(state, query, "models").await
}
pub async fn skills(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NodeQuery>,
) -> Response {
    metadata(state, query, "skills").await
}

#[derive(Deserialize)]
pub struct ConfigPatchQuery {
    node_id: Option<String>,
    scope: Option<String>,
}

pub async fn config(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NodeQuery>,
) -> Response {
    metadata(state, query, "config").await
}

pub async fn config_envs(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NodeQuery>,
) -> Response {
    metadata(state, query, "config_envs").await
}

#[derive(Deserialize)]
pub struct WorkspaceFilesQuery {
    node_id: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
pub struct WorkspaceFileQuery {
    node_id: Option<String>,
    path: Option<String>,
}

async fn resolve_metadata_node(state: &Arc<AppState>, node_id: Option<String>) -> Option<String> {
    if node_id.is_some() {
        return node_id;
    }
    let nodes = state.hub.views().await;
    select_node(
        &nodes,
        ExecutionKind::Operator,
        None,
        opencoder_core::message::now_ms(),
        None,
    )
    .map(|n| n.registration.id.clone())
}

pub async fn workspace_files(
    State(state): State<Arc<AppState>>,
    Query(query): Query<WorkspaceFilesQuery>,
) -> Response {
    let Some(node) = resolve_metadata_node(&state, query.node_id).await else {
        return response(RpcReply::error(503, "no online node for workspace query"));
    };
    let input = json!({
        "q": query.q,
        "limit": query.limit,
    });
    response(
        state
            .hub
            .call(
                &node,
                NodeOperation::Maintenance {
                    command: ExecutionCommand {
                        action: "workspace_files".into(),
                        input,
                    },
                },
            )
            .await,
    )
}

pub async fn workspace_file(
    State(state): State<Arc<AppState>>,
    Query(query): Query<WorkspaceFileQuery>,
) -> Response {
    let raw = query.path.as_deref().unwrap_or("").trim();
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.contains('\\')
        || raw.contains('\0')
        || raw.split('/').any(|seg| seg == ".." || seg == ".git")
    {
        return response(RpcReply::error(400, "invalid workspace file path"));
    }
    let Some(node) = resolve_metadata_node(&state, query.node_id).await else {
        return response(RpcReply::error(503, "no online node for workspace query"));
    };
    response(
        state
            .hub
            .call(
                &node,
                NodeOperation::Maintenance {
                    command: ExecutionCommand {
                        action: "workspace_file".into(),
                        input: json!({ "path": raw }),
                    },
                },
            )
            .await,
    )
}

/// PATCH /api/config?node_id=<id>&scope=repo|global|env — relay a scoped
/// config patch to the selected execution node. Validates `scope` before
/// touching the fleet hub so typos fail fast with 400.
pub async fn patch_config(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ConfigPatchQuery>,
    Json(patch): Json<Value>,
) -> Response {
    if let Some(other) = query
        .scope
        .as_deref()
        .filter(|scope| !matches!(*scope, "repo" | "global" | "env"))
    {
        return super::super::error_400(format!(
            "invalid scope `{other}`: expected repo, global or env"
        ));
    }
    let nodes = state.hub.views().await;
    let node = query.node_id.or_else(|| {
        select_node(
            &nodes,
            ExecutionKind::Operator,
            None,
            opencoder_core::message::now_ms(),
            None,
        )
        .map(|n| n.registration.id.clone())
    });
    let Some(node) = node else {
        return response(RpcReply::error(
            503,
            "no online node for configuration update",
        ));
    };
    response(
        state
            .hub
            .call(
                &node,
                NodeOperation::Maintenance {
                    command: ExecutionCommand {
                        action: "configure_scoped".into(),
                        input: json!({ "scope": query.scope, "patch": patch }),
                    },
                },
            )
            .await,
    )
}
pub async fn task(
    State(state): State<Arc<AppState>>,
    identity: Option<Extension<Identity>>,
    Path(node): Path<String>,
    Json(mut body): Json<Value>,
) -> Response {
    let sid = body["session_id"].as_str();
    let id = sid
        .or(body["id"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("operator-{}", ulid::Ulid::new()));
    let reply = if sid.is_some() {
        if !matches!(state.fleet.index(&id).await,Ok(Some(index)) if index.node_id==node) {
            return response(RpcReply::error(
                409,
                "conversation belongs to a different node",
            ));
        }
        executions::command_id(
            &state,
            &id,
            ExecutionCommand {
                action: "prompt".into(),
                input: body,
            },
        )
        .await
    } else {
        let op_ref = body["operator_id"].as_str().map(str::to_owned);
        let resolved_op = match super::super::operators::resolve_for_session_create(
            &state,
            &identity,
            ExecutionKind::Operator,
            Some(&node),
            op_ref.as_deref(),
        )
        .await
        {
            Ok(spec) => spec,
            Err(reply) => return response(reply),
        };
        if let Some(ref spec) = resolved_op {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("operator_id".into(), json!(spec.id));
            }
        }
        executions::submit(
            &state,
            CreateExecution {
                id: id.clone(),
                kind: ExecutionKind::Operator,
                target: body["agent"].as_str().map(str::to_owned),
                input: body,
                node_id: Some(node.clone()),
            },
        )
        .await
    };
    if reply.status >= 300 {
        return response(reply);
    }
    response(RpcReply::ok(
        json!({"task_id":id,"session_id":id,"node_id":node}),
    ))
}
pub async fn dialogs(
    State(state): State<Arc<AppState>>,
    Path(node): Path<String>,
    Query(query): Query<super::super::session::SessionKindQuery>,
) -> Response {
    let kind = match super::super::session::requested_query_kind(query.kind.as_deref()) {
        Ok(kind) => kind,
        Err(error) => return super::super::error_400(error),
    };
    match super::super::session::summaries(&state, Some(&node), kind, query.operator_id.as_deref())
        .await
    {
        Ok(rows) => response(RpcReply::ok(json!({
            "dialogs": rows
                .into_iter()
                .map(|r| {
                    json!({
                        "session_id": r["id"],
                        "title": r["title"],
                        "first_created_at": r["created_at"],
                        "last_created_at": r["updated_at"],
                        "status": r["status"],
                        "kind": r["kind"],
                        "node_id": r["node_id"],
                        "operator_id": r["operator_id"],
                        "execution_ref": r["execution_ref"],
                        "detail_error": r["detail_error"],
                    })
                })
                .collect::<Vec<_>>(),
        }))),
        Err(e) => response(RpcReply::error(500, e.to_string())),
    }
}
/// DELETE /api/nodes/:id/dialogs — bulk-clear the node's console dialogs.
/// Dialog rows live in the node's own runtime store, so the control plane
/// decides what is safe to drop from the selected execution index and forwards
/// a `dialogs_clear` maintenance command to the node: executions still
/// pending/running/cancelling (and interrupted, i.e. resumable) survive and
/// are reported as `skipped`; only the requested Operator or Agent lane is
/// deleted, so the two conversation lists never affect one another.
pub async fn clear_dialogs(
    State(state): State<Arc<AppState>>,
    Path(node): Path<String>,
    Query(query): Query<super::super::session::SessionKindQuery>,
) -> Response {
    let known = state
        .fleet
        .nodes()
        .await
        .map(|nodes| nodes.iter().any(|n| n.id == node))
        .unwrap_or(false);
    if !known {
        return response(RpcReply::error(404, "node not found"));
    }
    let kind = match super::super::session::requested_query_kind(query.kind.as_deref()) {
        Ok(kind) => kind,
        Err(error) => return super::super::error_400(error),
    };
    let mut indexes = match state.fleet.indexes(Some(&node), Some(kind), 500).await {
        Ok(rows) => rows,
        Err(e) => return response(RpcReply::error(500, e.to_string())),
    };
    let visible = match super::super::session::visible_dialog_ids(
        &state,
        &node,
        kind,
        query.operator_id.as_deref(),
    )
    .await
    {
        Ok(ids) => ids,
        Err(e) => return response(RpcReply::error(500, e.to_string())),
    };
    indexes.retain(|index| visible.contains(&index.id));
    let droppable = |status: &ExecutionStatus| {
        matches!(
            status,
            ExecutionStatus::Idle
                | ExecutionStatus::Done
                | ExecutionStatus::Error
                | ExecutionStatus::Cancelled
        )
    };
    let drop_ids: Vec<String> = indexes
        .iter()
        .filter(|ix| droppable(&ix.status))
        .map(|ix| ix.id.clone())
        .collect();
    let mut skipped: Vec<String> = indexes
        .iter()
        .filter(|ix| !droppable(&ix.status))
        .map(|ix| ix.id.clone())
        .collect();
    if query.dry_run.unwrap_or(false) {
        return response(RpcReply::ok(json!({
            "ok": true,
            "kind": kind,
            "dry_run": true,
            "selected": drop_ids,
            "skipped": skipped,
        })));
    }
    let reply = state
        .hub
        .call(
            &node,
            NodeOperation::Maintenance {
                command: ExecutionCommand {
                    action: "dialogs_clear".into(),
                    input: json!({
                        "kind": kind,
                        "sessions": drop_ids,
                    }),
                },
            },
        )
        .await;
    if reply.status >= 300 {
        return response(reply);
    }
    if let Some(extra) = reply.body["skipped"].as_array() {
        for value in extra {
            if let Some(id) = value.as_str() {
                if !skipped.iter().any(|known| known == id) {
                    skipped.push(id.to_owned());
                }
            }
        }
    }
    // A node may have started an execution after our index read. Keep every
    // node-skipped reference, including its control-plane index.
    let drop_ids: Vec<_> = drop_ids
        .into_iter()
        .filter(|id| !skipped.contains(id))
        .collect();
    if !drop_ids.is_empty() {
        if let Err(e) = state
            .fleet
            .delete_terminal_indexes(&node, kind, &drop_ids)
            .await
        {
            return response(RpcReply::error(500, format!("delete_indexes: {e:#}")));
        }
    }
    let removed = reply
        .body
        .get("removed")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    response(RpcReply::ok(
        json!({"ok": true, "kind": kind, "removed": removed, "skipped": skipped}),
    ))
}

pub async fn owner(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.fleet.index(&id).await {
        Ok(Some(index)) => response(RpcReply::ok(
            json!({"task":{"task_id":id,"session_id":id,"node_id":index.node_id,"status":index.status},"node_id":index.node_id,"task_id":id}),
        )),
        Ok(None) => response(RpcReply::error(404, "execution not found")),
        Err(e) => response(RpcReply::error(500, e.to_string())),
    }
}
pub async fn cancel(
    State(state): State<Arc<AppState>>,
    Path((node, id)): Path<(String, String)>,
) -> Response {
    if !matches!(state.fleet.index(&id).await,Ok(Some(index)) if index.node_id==node) {
        return response(RpcReply::error(
            409,
            "execution belongs to a different node",
        ));
    }
    response(
        executions::command_id(
            &state,
            &id,
            ExecutionCommand {
                action: "cancel".into(),
                input: Value::Null,
            },
        )
        .await,
    )
}

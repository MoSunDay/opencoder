//! Control-plane Operator registry reads (`GET /api/operators`,
//! `GET /api/nodes/:id/operators`, `GET /api/nodes/:id/operators/:op`,
//! `GET /api/nodes/:id/operators/:op/status`) and shared DTOs/helpers.

mod mutate;
mod resolve;
pub use mutate::{create, delete, update};
pub use resolve::{resolve_filter_id, resolve_for_session_create};

use super::{error_404, error_500, response};
use crate::AppState;
use axum::{
    extract::{Path, State},
    response::Response,
    Extension,
};
use opencoder_core::{
    fleet::{EgressPolicy, ExecutionCommand, NodeOperation, OperatorSpec, PathGrant, RpcReply},
    identity::Identity,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Deserialize)]
pub struct CreateOperatorInput {
    pub name: String,
    #[serde(default)]
    pub linux_username: Option<String>,
    #[serde(default)]
    pub home_dir: Option<String>,
    #[serde(default)]
    pub path_grants: Vec<PathGrant>,
    #[serde(default)]
    pub egress_policy: Option<EgressPolicy>,
}

#[derive(Debug, Deserialize)]
pub struct PatchOperatorInput {
    #[serde(default)]
    pub path_grants: Option<Vec<PathGrant>>,
    #[serde(default)]
    pub egress_policy: Option<EgressPolicy>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub struct DeleteOperatorQuery {
    #[serde(default)]
    pub purge_home: bool,
}

pub(super) fn actor_name(identity: &Option<Extension<Identity>>) -> &str {
    identity
        .as_ref()
        .map(|Extension(id)| id.name.as_str())
        .unwrap_or("admin")
}

pub(super) fn operator_json(spec: &OperatorSpec, node_name: &str, node_online: bool) -> Value {
    let summary = spec.summary();
    json!({
        "id": spec.id,
        "node_id": spec.node_id,
        "node_name": node_name,
        "node_online": node_online,
        "name": spec.name,
        "role": spec.role,
        "linux_username": spec.linux_username,
        "uid": spec.uid,
        "gid": spec.gid,
        "home_dir": spec.home_dir,
        "path_grants": spec.path_grants,
        "path_grant_count": summary.path_grant_count,
        "egress_mode": summary.egress_mode,
        "egress_policy": spec.egress_policy,
        "enabled": spec.enabled,
        "health_error": spec.health_error,
        "created_at": spec.created_at,
        "updated_at": spec.updated_at,
    })
}

pub(super) async fn resolve_node_meta(
    state: &AppState,
    node_id: &str,
) -> Result<Option<(String, bool)>, String> {
    let nodes = state.fleet.nodes().await.map_err(|e| e.to_string())?;
    let Some(reg) = nodes.into_iter().find(|n| n.id == node_id) else {
        return Ok(None);
    };
    let online = state
        .hub
        .views()
        .await
        .into_iter()
        .any(|v| v.registration.id == node_id && v.online);
    Ok(Some((reg.name, online)))
}

pub(super) async fn resolve_operator_on_node(
    state: &AppState,
    node_id: &str,
    op_ref: &str,
) -> Result<Option<OperatorSpec>, String> {
    if let Some(op) = state
        .fleet
        .get_operator(op_ref)
        .await
        .map_err(|e| e.to_string())?
    {
        if op.node_id == node_id {
            return Ok(Some(op));
        }
        return Ok(None);
    }
    state
        .fleet
        .get_operator_by_name(node_id, op_ref)
        .await
        .map_err(|e| e.to_string())
}

/// GET /api/operators — fleet-wide Operator list grouped by node for selectors.
pub async fn list_all(State(state): State<Arc<AppState>>) -> Response {
    let nodes = match state.fleet.nodes().await {
        Ok(nodes) => nodes,
        Err(e) => return error_500(e.to_string()),
    };
    let views = state.hub.views().await;
    let online_map: HashMap<String, bool> = views
        .into_iter()
        .map(|v| (v.registration.id, v.online))
        .collect();

    let mut all_ops = match state.fleet.list_operators(None).await {
        Ok(ops) => ops,
        Err(e) => return error_500(e.to_string()),
    };
    let has_root: std::collections::HashSet<&str> = all_ops
        .iter()
        .filter(|op| op.role == opencoder_core::fleet::OperatorRole::Root)
        .map(|op| op.node_id.as_str())
        .collect();
    let missing_roots: Vec<&str> = nodes
        .iter()
        .filter(|node| !has_root.contains(node.id.as_str()))
        .map(|node| node.id.as_str())
        .collect();
    if !missing_roots.is_empty() {
        for node_id in missing_roots {
            if let Err(e) = state.fleet.ensure_root_operator(node_id).await {
                return error_500(e.to_string());
            }
        }
        all_ops = match state.fleet.list_operators(None).await {
            Ok(ops) => ops,
            Err(e) => return error_500(e.to_string()),
        };
    }

    let mut ops_by_node: HashMap<&str, Vec<&OperatorSpec>> = HashMap::with_capacity(nodes.len());
    for op in &all_ops {
        ops_by_node.entry(op.node_id.as_str()).or_default().push(op);
    }

    let mut groups = Vec::with_capacity(nodes.len());
    let mut flat = Vec::with_capacity(all_ops.len());
    for node in &nodes {
        let online = online_map.get(&node.id).copied().unwrap_or(false);
        let node_ops: Vec<Value> = ops_by_node
            .get(node.id.as_str())
            .into_iter()
            .flat_map(|ops| ops.iter())
            .map(|op| operator_json(op, &node.name, online))
            .collect();
        flat.extend(node_ops.iter().cloned());
        groups.push(json!({
            "node_id": node.id,
            "node_name": node.name,
            "online": online,
            "operators": node_ops,
        }));
    }
    response(RpcReply::ok(json!({
        "operators": flat,
        "groups": groups,
    })))
}

/// GET /api/nodes/:id/operators — list all Operators registered on one node.
pub async fn list_node(
    State(state): State<Arc<AppState>>,
    Path(node_id): Path<String>,
) -> Response {
    let (node_name, online) = match resolve_node_meta(&state, &node_id).await {
        Ok(Some(meta)) => meta,
        Ok(None) => return error_404("node not found"),
        Err(e) => return error_500(e),
    };
    if let Err(e) = state.fleet.ensure_root_operator(&node_id).await {
        return error_500(e.to_string());
    }
    let ops = match state.fleet.list_operators(Some(&node_id)).await {
        Ok(ops) => ops,
        Err(e) => return error_500(e.to_string()),
    };
    let rows: Vec<Value> = ops
        .iter()
        .map(|op| operator_json(op, &node_name, online))
        .collect();
    response(RpcReply::ok(json!({
        "node_id": node_id,
        "node_name": node_name,
        "online": online,
        "operators": rows,
    })))
}

/// GET /api/nodes/:id/operators/:op — inspect one Operator by ID or name.
pub async fn get(
    State(state): State<Arc<AppState>>,
    Path((node_id, op_ref)): Path<(String, String)>,
) -> Response {
    let (node_name, online) = match resolve_node_meta(&state, &node_id).await {
        Ok(Some(meta)) => meta,
        Ok(None) => return error_404("node not found"),
        Err(e) => return error_500(e),
    };
    let _ = state.fleet.ensure_root_operator(&node_id).await;
    match resolve_operator_on_node(&state, &node_id, &op_ref).await {
        Ok(Some(spec)) => response(RpcReply::ok(operator_json(&spec, &node_name, online))),
        Ok(None) => error_404("operator not found"),
        Err(e) => error_500(e),
    }
}

/// GET /api/nodes/:id/operators/:op/status — relay live node UID/ACL/eBPF telemetry.
pub async fn status(
    State(state): State<Arc<AppState>>,
    Path((node_id, op_ref)): Path<(String, String)>,
) -> Response {
    match resolve_node_meta(&state, &node_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return error_404("node not found"),
        Err(e) => return error_500(e),
    }
    let _ = state.fleet.ensure_root_operator(&node_id).await;
    let current = match resolve_operator_on_node(&state, &node_id, &op_ref).await {
        Ok(Some(spec)) => spec,
        Ok(None) => return error_404("operator not found"),
        Err(e) => return error_500(e),
    };
    let reply = state
        .hub
        .call(
            &node_id,
            NodeOperation::Maintenance {
                command: ExecutionCommand {
                    action: "operator_status".into(),
                    input: json!({
                        "id": current.id,
                        "linux_username": current.linux_username,
                        "uid": current.uid,
                        "role": current.role,
                        "home_dir": current.home_dir,
                    }),
                },
            },
        )
        .await;
    response(reply)
}

//! Admin-only Operator provisioning, policy update, and deletion handlers with
//! node-first transactional commit semantics and structured audit logging.

use super::{
    actor_name, operator_json, resolve_node_meta, resolve_operator_on_node, CreateOperatorInput,
    DeleteOperatorQuery, PatchOperatorInput,
};
use crate::{
    api::{error_400, error_404, error_409, error_500, response, users::require_admin},
    AppState,
};
use axum::{
    extract::{Path, Query, State},
    response::Response,
    Extension, Json,
};
use opencoder_core::{
    fleet::{
        DeleteOperatorRequest, EgressPolicy, ExecutionCommand, NodeOperation, OperatorRole,
        OperatorSpec, ProvisionOperatorRequest, RpcReply, UpdateOperatorRequest,
    },
    identity::Identity,
};
use serde_json::{json, Value};
use std::sync::Arc;

/// POST /api/nodes/:id/operators — admin-only creation + node Linux provisioning.
pub async fn create(
    State(state): State<Arc<AppState>>,
    identity: Option<Extension<Identity>>,
    Path(node_id): Path<String>,
    Json(input): Json<CreateOperatorInput>,
) -> Response {
    if let Some(denied) = require_admin(&identity) {
        return denied;
    }
    let (node_name, _) = match resolve_node_meta(&state, &node_id).await {
        Ok(Some(meta)) => meta,
        Ok(None) => return error_404("node not found"),
        Err(e) => return error_500(e),
    };
    let now_ms = opencoder_core::message::now_ms();
    let name = input.name.trim().to_owned();
    let linux_username = input
        .linux_username
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| format!("op-{name}"));
    let home_dir = input
        .home_dir
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| format!("/home/{linux_username}"));
    let mut spec = OperatorSpec {
        id: format!("op-{}", ulid::Ulid::new()),
        node_id: node_id.clone(),
        name,
        role: OperatorRole::Isolated,
        linux_username,
        uid: None,
        gid: None,
        home_dir,
        path_grants: input.path_grants,
        egress_policy: input.egress_policy.unwrap_or(EgressPolicy::DenyAll),
        enabled: true,
        health_error: None,
        created_at: now_ms,
        updated_at: now_ms,
    };
    if let Err(msg) = spec.validate() {
        return error_400(msg);
    }

    match state.fleet.list_operators(Some(&node_id)).await {
        Ok(existing) => {
            if existing.iter().any(|o| o.name == spec.name) {
                return error_409(format!("operator '{}' already exists on node", spec.name));
            }
            if existing
                .iter()
                .any(|o| o.linux_username == spec.linux_username)
            {
                return error_409(format!(
                    "linux_username '{}' is already bound on node",
                    spec.linux_username
                ));
            }
        }
        Err(e) => return error_500(e.to_string()),
    }

    let payload = match serde_json::to_value(&ProvisionOperatorRequest { spec: spec.clone() }) {
        Ok(v) => v,
        Err(e) => return error_500(e.to_string()),
    };
    let reply = state
        .hub
        .call(
            &node_id,
            NodeOperation::Maintenance {
                command: ExecutionCommand {
                    action: "operator_provision".into(),
                    input: payload,
                },
            },
        )
        .await;
    if !(200..300).contains(&reply.status) {
        return response(reply);
    }

    if let Some(uid) = reply.body.get("uid").and_then(Value::as_u64) {
        spec.uid = u32::try_from(uid).ok();
    }
    if let Some(gid) = reply.body.get("gid").and_then(Value::as_u64) {
        spec.gid = u32::try_from(gid).ok();
    }
    if let Some(home) = reply.body.get("home_dir").and_then(Value::as_str) {
        if !home.is_empty() {
            spec.home_dir = home.to_owned();
        }
    }
    spec.health_error = reply
        .body
        .get("health_error")
        .and_then(Value::as_str)
        .map(str::to_owned);

    if let Err(e) = state.fleet.upsert_operator(&spec).await {
        return error_500(e.to_string());
    }
    tracing::info!(
        actor = actor_name(&identity),
        action = "operator.create",
        node_id = %node_id,
        operator_id = %spec.id,
        linux_username = %spec.linux_username,
        egress = ?spec.egress_policy.mode(),
        "provisioned operator"
    );
    response(RpcReply::ok(operator_json(&spec, &node_name, true)))
}

/// PATCH /api/nodes/:id/operators/:op — admin-only policy/grants/enabled update.
pub async fn update(
    State(state): State<Arc<AppState>>,
    identity: Option<Extension<Identity>>,
    Path((node_id, op_ref)): Path<(String, String)>,
    Json(patch): Json<PatchOperatorInput>,
) -> Response {
    if let Some(denied) = require_admin(&identity) {
        return denied;
    }
    let (node_name, _) = match resolve_node_meta(&state, &node_id).await {
        Ok(Some(meta)) => meta,
        Ok(None) => return error_404("node not found"),
        Err(e) => return error_500(e),
    };
    let current = match resolve_operator_on_node(&state, &node_id, &op_ref).await {
        Ok(Some(spec)) => spec,
        Ok(None) => return error_404("operator not found"),
        Err(e) => return error_500(e),
    };
    if current.role == OperatorRole::Root {
        return error_400("built-in root operator cannot be modified");
    }

    let previous_path_grants = current.path_grants.clone();
    let mut next = current.clone();
    if let Some(grants) = patch.path_grants {
        next.path_grants = grants;
    }
    if let Some(policy) = patch.egress_policy {
        next.egress_policy = policy;
    }
    if let Some(enabled) = patch.enabled {
        next.enabled = enabled;
    }
    next.updated_at = opencoder_core::message::now_ms();
    if let Err(msg) = next.validate() {
        return error_400(msg);
    }

    let payload = match serde_json::to_value(&UpdateOperatorRequest {
        spec: next.clone(),
        previous_path_grants,
    }) {
        Ok(v) => v,
        Err(e) => return error_500(e.to_string()),
    };
    let reply = state
        .hub
        .call(
            &node_id,
            NodeOperation::Maintenance {
                command: ExecutionCommand {
                    action: "operator_update".into(),
                    input: payload,
                },
            },
        )
        .await;
    if !(200..300).contains(&reply.status) {
        return response(reply);
    }
    next.health_error = reply
        .body
        .get("health_error")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Err(e) = state.fleet.upsert_operator(&next).await {
        return error_500(e.to_string());
    }
    tracing::info!(
        actor = actor_name(&identity),
        action = "operator.update",
        node_id = %node_id,
        operator_id = %next.id,
        enabled = next.enabled,
        egress = ?next.egress_policy.mode(),
        "updated operator"
    );
    response(RpcReply::ok(operator_json(&next, &node_name, true)))
}

/// DELETE /api/nodes/:id/operators/:op — admin-only delete with active-run & root guard.
pub async fn delete(
    State(state): State<Arc<AppState>>,
    identity: Option<Extension<Identity>>,
    Path((node_id, op_ref)): Path<(String, String)>,
    Query(query): Query<DeleteOperatorQuery>,
) -> Response {
    if let Some(denied) = require_admin(&identity) {
        return denied;
    }
    match resolve_node_meta(&state, &node_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return error_404("node not found"),
        Err(e) => return error_500(e),
    }
    let current = match resolve_operator_on_node(&state, &node_id, &op_ref).await {
        Ok(Some(spec)) => spec,
        Ok(None) => return error_404("operator not found"),
        Err(e) => return error_500(e),
    };
    if current.role == OperatorRole::Root {
        return error_400("built-in root operator cannot be deleted");
    }
    match state
        .fleet
        .count_active_executions_for_operator(&current.id)
        .await
    {
        Ok(active) if active > 0 => {
            return error_409("operator has active executions; stop them before deleting");
        }
        Err(e) => return error_500(e.to_string()),
        Ok(_) => {}
    }

    let payload = match serde_json::to_value(&DeleteOperatorRequest {
        id: current.id.clone(),
        linux_username: current.linux_username.clone(),
        home_dir: current.home_dir.clone(),
        path_grants: current.path_grants.clone(),
        purge_home: query.purge_home,
    }) {
        Ok(v) => v,
        Err(e) => return error_500(e.to_string()),
    };
    let reply = state
        .hub
        .call(
            &node_id,
            NodeOperation::Maintenance {
                command: ExecutionCommand {
                    action: "operator_delete".into(),
                    input: payload,
                },
            },
        )
        .await;
    if !(200..300).contains(&reply.status) {
        return response(reply);
    }
    if let Err(e) = state.fleet.delete_operator(&current.id).await {
        return error_500(e.to_string());
    }
    tracing::info!(
        actor = actor_name(&identity),
        action = "operator.delete",
        node_id = %node_id,
        operator_id = %current.id,
        purge_home = query.purge_home,
        "deleted operator"
    );
    response(RpcReply::ok(json!({"ok": true, "id": current.id})))
}

//! Session-to-Operator resolution, RBAC enforcement for `root` Operator
//! sessions, and Operator filter normalization for dialog/session listings.

use super::actor_name;
use crate::AppState;
use axum::Extension;
use opencoder_core::{
    fleet::{ExecutionKind, OperatorRole, OperatorSpec, RpcReply},
    identity::Identity,
};

/// Resolve and authorize an explicit `operator_id` on session creation.
/// Returns `Ok(None)` when `kind != Operator` or no `operator_id` was supplied
/// (preserving 100% compatibility with legacy callers).
pub async fn resolve_for_session_create(
    state: &AppState,
    identity: &Option<Extension<Identity>>,
    kind: ExecutionKind,
    requested_node: Option<&str>,
    operator_ref: Option<&str>,
) -> Result<Option<OperatorSpec>, RpcReply> {
    if kind != ExecutionKind::Operator {
        return Ok(None);
    }
    let Some(op_ref) = operator_ref.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };

    if let Some(node_id) = requested_node {
        if let Ok(nodes) = state.fleet.nodes().await {
            if nodes.iter().any(|n| n.id == node_id) {
                let _ = state.fleet.ensure_root_operator(node_id).await;
            }
        }
    }

    let found = match state.fleet.get_operator(op_ref).await {
        Ok(Some(spec)) => Some(spec),
        Ok(None) => match requested_node {
            Some(node_id) => state
                .fleet
                .get_operator_by_name(node_id, op_ref)
                .await
                .map_err(|e| RpcReply::error(500, e.to_string()))?,
            None => None,
        },
        Err(e) => return Err(RpcReply::error(500, e.to_string())),
    };
    let Some(spec) = found else {
        return Err(RpcReply::error(404, format!("operator not found: {op_ref}")));
    };

    if let Some(node_id) = requested_node {
        if spec.node_id != node_id {
            return Err(RpcReply::error(
                400,
                "operator belongs to a different node",
            ));
        }
    }
    if !spec.enabled {
        return Err(RpcReply::error(
            409,
            format!("operator '{}' is disabled", spec.name),
        ));
    }
    if let Some(ref err) = spec.health_error {
        return Err(RpcReply::error(
            409,
            format!("operator '{}' is unhealthy: {err}", spec.name),
        ));
    }
    if spec.role == OperatorRole::Root {
        if let Some(Extension(id)) = identity {
            if !id.is_admin() {
                return Err(RpcReply::error(
                    403,
                    "仅管理员可使用节点 root Operator",
                ));
            }
        }
        tracing::info!(
            actor = actor_name(identity),
            action = "operator.root_session",
            node_id = %spec.node_id,
            operator_id = %spec.id,
            "authorized root operator session"
        );
    }
    Ok(Some(spec))
}

/// Resolve an Operator filter query (`operator_id` or `name` scoped to `node`).
pub async fn resolve_filter_id(
    state: &AppState,
    node: Option<&str>,
    op_ref: &str,
) -> anyhow::Result<Option<String>> {
    let trimmed = op_ref.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Some(node_id) = node {
        if state
            .fleet
            .nodes()
            .await?
            .iter()
            .any(|n| n.id == node_id)
        {
            let _ = state.fleet.ensure_root_operator(node_id).await;
        }
    }
    if let Some(spec) = state.fleet.get_operator(trimmed).await? {
        if node.is_none_or(|n| spec.node_id == n) {
            return Ok(Some(spec.id));
        }
        return Ok(None);
    }
    if let Some(node_id) = node {
        if let Some(spec) = state.fleet.get_operator_by_name(node_id, trimmed).await? {
            return Ok(Some(spec.id));
        }
    }
    Ok(None)
}

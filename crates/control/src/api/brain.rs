use super::{error_400, error_404, error_500, response};
use crate::AppState;
use axum::{
    extract::{Path, State},
    response::Response,
    Json,
};
use opencoder_core::fleet::*;
use serde_json::json;
use std::sync::Arc;

pub async fn bind(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(target): Json<CapabilityTarget>,
) -> Response {
    if let Err(error) = opencoder_brain::contracts::validate_fields(&target.required_inputs)
        .and_then(|_| opencoder_brain::contracts::validate_fields(&target.required_outputs))
    {
        return error_400(error.to_string());
    }
    if !matches!(
        target.kind,
        ExecutionKind::Agent
            | ExecutionKind::Team
            | ExecutionKind::Dag
            | ExecutionKind::Todos
            | ExecutionKind::Operator
    ) || target.target.trim().is_empty()
    {
        return error_400("capability target must name an agent, team, workflow or operator");
    }
    // Targets are stored trimmed so bind and the agent grouping agree on one
    // agent key (a padded " act" would otherwise group apart from "act").
    let target = CapabilityTarget {
        target: target.target.trim().to_string(),
        ..target
    };
    let mut identity = target.clone();
    identity.required_inputs.sort();
    identity.required_outputs.sort();
    let _lock = match state.fleet.request_lock("capability", &id).await {
        Ok(lock) => lock,
        Err(error) => return error_500(error.to_string()),
    };
    match state.store.get_brain_capability(&id).await {
        Ok(Some(_)) => {}
        Ok(None) => return error_404("capability not found"),
        Err(error) => return error_500(error.to_string()),
    }
    let (existing_caps, targets_map) = match tokio::try_join!(
        state.store.list_brain_capabilities(),
        state.fleet.definitions_map("capability_target"),
    ) {
        Ok(pair) => pair,
        Err(error) => return error_500(error.to_string()),
    };
    for capability in existing_caps {
        let existing_id = &capability.capability.id;
        let Some(value) = targets_map.get(existing_id).cloned() else {
            continue;
        };
        let existing = match serde_json::from_value::<CapabilityTarget>(value) {
            Ok(mut value) => {
                value.target = value.target.trim().to_owned();
                value.required_inputs.sort();
                value.required_outputs.sort();
                value
            }
            Err(error) => return error_500(error.to_string()),
        };
        if json!(existing) == json!(identity) {
            if existing_id == &id {
                return response(RpcReply::ok(json!(target)));
            }
            return response(RpcReply {
                status: 409,
                body: json!({"error":"相同能力绑定已存在，请复用已有能力", "code":"duplicate_binding",
                    "details":{"id":existing_id,"name":capability.capability.summary}}),
            });
        }
    }
    if target.kind == ExecutionKind::Agent
        && opencoder_core::agent::read_agent_meta(&target.target).is_none()
        && !opencoder_core::builtin_agents()
            .iter()
            .any(|a| a.name == target.target)
    {
        tracing::warn!(
            capability = %id,
            agent = %target.target,
            "capability bound to an unknown agent; keeping the bind (lenient gate)"
        );
    }
    match state
        .fleet
        .put_definition("capability_target", &id, &json!(target))
        .await
    {
        Ok(()) => {
            state.brain_catalog_cache.invalidate();
            response(RpcReply::ok(json!(target)))
        }
        Err(error) => error_500(error.to_string()),
    }
}
pub async fn target(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.fleet.definition("capability_target", &id).await {
        Ok(value) => response(RpcReply::ok(json!({"target":value}))),
        Err(error) => error_500(error.to_string()),
    }
}

/// Agent name → capability snapshots bound to that agent. Capabilities
/// without an agent binding (missing, unreadable, unparsable or non-agent
/// target) are skipped; BTreeMap keeps the agent order stable.
/// Zero-clone revision-cached agent capability grouping backed by a single
/// batched `definitions_map("capability_target")` query (eliminating N+1 reads).
pub async fn agent_capability_groups_cached(
    state: &AppState,
) -> anyhow::Result<Arc<super::brain_runs::catalog::AgentCapabilityGroups>> {
    if let Some(hit) = state.brain_catalog_cache.get_agent_groups() {
        return Ok(hit);
    }
    let observed_rev = state.brain_catalog_cache.revision();
    let (capabilities, targets_map) = tokio::try_join!(
        state.store.list_brain_capabilities(),
        state.fleet.definitions_map("capability_target"),
    )?;
    let mut groups: std::collections::BTreeMap<String, Vec<serde_json::Value>> =
        std::collections::BTreeMap::new();
    for capability in capabilities {
        let Some(binding) = targets_map.get(&capability.capability.id) else {
            continue;
        };
        let target: CapabilityTarget = match serde_json::from_value(binding.clone()) {
            Ok(target) => target,
            Err(_) => continue,
        };
        if target.kind != ExecutionKind::Agent || target.target.trim().is_empty() {
            continue;
        }
        groups
            .entry(target.target.trim().to_string())
            .or_default()
            .push(json!({
                "id": capability.capability.id,
                "summary": capability.capability.summary,
            }));
    }
    let snapshot = Arc::new(groups.into_iter().collect::<Vec<_>>());
    state
        .brain_catalog_cache
        .put_agent_groups(observed_rev, Arc::clone(&snapshot));
    Ok(snapshot)
}

pub(crate) async fn agent_capability_groups(
    state: &AppState,
) -> anyhow::Result<Vec<(String, Vec<serde_json::Value>)>> {
    Ok((*agent_capability_groups_cached(state).await?).clone())
}

pub async fn agents(State(state): State<Arc<AppState>>) -> Response {
    match agent_capability_groups_cached(&state).await {
        Ok(groups) => response(RpcReply::ok(json!({
            "agents": groups
                .iter()
                .map(|(agent, capabilities)| {
                    json!({"agent": agent, "capabilities": capabilities})
                })
                .collect::<Vec<_>>()
        }))),
        Err(error) => error_500(error.to_string()),
    }
}

/// Fleet cleanup belongs to the Server; the standalone Web has no Fleet store.
pub async fn delete_capability(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let _catalog = match state.fleet.request_lock("brain-catalog", "registry").await {
        Ok(lock) => lock,
        Err(error) => return error_500(error.to_string()),
    };
    let _lock = match state.fleet.request_lock("capability", &id).await {
        Ok(lock) => lock,
        Err(error) => return error_500(error.to_string()),
    };
    let result = async {
        let references = super::brain_runs::maintenance::references(
            &state,
            super::brain_runs::maintenance::Removing::Capability(&id),
        )
        .await?;
        if !references.is_empty() {
            return Ok(response(RpcReply::error(
                409,
                format!("capability is referenced by: {}", references.join(", ")),
            )));
        }
        let exists = state.brain.get_capability(&id).await?.is_some()
            || state
                .fleet
                .definition("capability_target", &id)
                .await?
                .is_some()
            || state
                .fleet
                .definition("brain_capability_meta", &id)
                .await?
                .is_some();
        if !exists {
            return Ok(error_404(format!("brain capability not found: {id}")));
        }
        // Retry also clears metadata left behind by a prior partial failure.
        state.brain.delete_capability(&id).await?;
        for kind in ["capability_target", "brain_capability_meta"] {
            state.fleet.delete_definition(kind, &id).await?;
        }
        state.brain_catalog_cache.invalidate();
        Ok::<_, anyhow::Error>(response(RpcReply::ok(json!({"ok":true,"deleted":id}))))
    }
    .await;
    match result {
        Ok(reply) => reply,
        Err(error) => error_500(format!("delete brain capability: {error:#}")),
    }
}

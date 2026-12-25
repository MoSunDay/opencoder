use super::{error_400, error_500, response};
use crate::AppState;
use axum::{
    extract::{Path, State},
    response::Response,
    Json,
};
use opencoder_core::fleet::*;
use serde_json::{json, Value};
use std::sync::Arc;

pub async fn nodes(State(state): State<Arc<AppState>>) -> Response {
    let nodes: Vec<_> = state
        .hub
        .views()
        .await
        .into_iter()
        .map(|node| {
            let status = if !node.online {
                "lost"
            } else if node
                .snapshot
                .as_ref()
                .is_some_and(|s| s.active_agent_loops > 0)
            {
                "busy"
            } else {
                "idle"
            };
            let mut value = serde_json::to_value(node).unwrap_or_else(|_| json!({}));
            value["status"] = json!(status);
            value
        })
        .collect();
    response(RpcReply::ok(json!({"nodes":nodes})))
}
/// Negotiates node task-file support and the executing node image digest.
pub async fn execution_capabilities(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    if !valid_id(&id) {
        return error_400("invalid node id");
    }
    response(
        state
            .hub
            .call(
                &id,
                NodeOperation::Brain {
                    execution: ExecutionRef {
                        id: "dag-capability-probe".into(),
                        kind: ExecutionKind::Dag,
                    },
                    action: "capability_probe".into(),
                    input: json!({"private_files":true}),
                },
            )
            .await,
    )
}

pub async fn unregister(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    use crate::transport::UnregisterResult;
    match state.hub.unregister(&id, &state.fleet).await {
        Ok(UnregisterResult::Removed) => response(RpcReply::ok(json!({"ok": true}))),
        Ok(UnregisterResult::NotFound) => response(RpcReply::error(404, "node not found")),
        Ok(UnregisterResult::Connected) => response(RpcReply::error(
            409,
            "节点仍有活动连接，请先停止节点服务，离线后再删除注册",
        )),
        Err(error) => error_500(format!("unregister node: {error:#}")),
    }
}
pub async fn maintain(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(command): Json<ExecutionCommand>,
) -> Response {
    let _permit = if crate::admission::maintenance_requires_admission(&command) {
        let _placement = state.placement.lock().await;
        match state.admission.enter().await {
            Ok(permit) => Some(permit),
            Err(error) => return response(RpcReply::error(503, error)),
        }
    } else {
        None
    };
    response(
        state
            .hub
            .call(&id, NodeOperation::Maintenance { command })
            .await,
    )
}
pub async fn teams(State(state): State<Arc<AppState>>) -> Response {
    match state.fleet.definitions("team").await {
        Ok(teams) => response(RpcReply::ok(json!({
            "teams": teams
                .into_iter()
                .filter(|team| team["name"].as_str() != Some("system"))
                .collect::<Vec<_>>()
        }))),
        Err(error) => error_500(error.to_string()),
    }
}
pub async fn save_team(
    State(state): State<Arc<AppState>>,
    Json(mut team): Json<TeamDefinition>,
) -> Response {
    if let Err(error) = team.validate() {
        return error_400(error);
    }
    let serialized = match serde_json::to_value(&team) {
        Ok(value) => value,
        Err(error) => return error_500(format!("serialize team: {error}")),
    };
    match state
        .fleet
        .put_definition("team", &team.name, &serialized)
        .await
    {
        Ok(()) => response(RpcReply::ok(serialized)),
        Err(error) => error_500(error.to_string()),
    }
}
pub async fn dag_defs(State(state): State<Arc<AppState>>) -> Response {
    match state.fleet.definitions("dag").await {
        Ok(defs) => response(RpcReply::ok(json!(defs))),
        Err(error) => error_500(error.to_string()),
    }
}
pub async fn save_dag(State(state): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let spec: opencoder_dag::DagSpec =
        match opencoder_dag::decode_spec(body.get("spec").unwrap_or(&body)) {
            Ok(spec) => spec,
            Err(error) => return error_400(error),
        };
    if let Err(errors) = opencoder_dag::validate(&spec) {
        return error_400(errors.join("; "));
    }
    // The estimate is definition metadata next to `spec`, not part of the
    // strictly decoded spec itself; malformed values never reach storage.
    let estimate = match crate::api::executions::memory_estimate_bytes(Some(&body)) {
        Ok(estimate) => estimate,
        Err(reply) => return response(reply),
    };
    // A rolling release may have multiple Server processes saving the same
    // definition. Serialize the read/replace so creation time stays stable.
    let _lock = match state.fleet.request_lock("dag_definition", &spec.name).await {
        Ok(lock) => lock,
        Err(error) => return error_500(error.to_string()),
    };
    let previous = match state.fleet.definition("dag", &spec.name).await {
        Ok(previous) => previous,
        Err(error) => return error_500(error.to_string()),
    };
    if previous
        .as_ref()
        .is_some_and(|old| dag_unchanged(old, &spec, estimate))
    {
        if let Some(old) = previous {
            return response(RpcReply::ok(old));
        }
    }
    match crate::catalog_guard::duplicate_dag(&state, &spec).await {
        Ok(Some(reply)) => return response(reply),
        Ok(None) => {}
        Err(error) => return error_500(error.to_string()),
    }
    let definition = dag_definition(
        &spec,
        previous.as_ref(),
        opencoder_core::message::now_ms(),
        estimate,
    );
    match state
        .fleet
        .put_definition("dag", &spec.name, &definition)
        .await
    {
        Ok(()) => response(RpcReply::ok(definition)),
        Err(error) => error_500(error.to_string()),
    }
}

/// True when a save would change nothing the envelope tracks: spec, the
/// optional memory estimate and both timestamps already present.
pub(crate) fn dag_unchanged(
    old: &Value,
    spec: &opencoder_dag::DagSpec,
    estimate: Option<u64>,
) -> bool {
    old["created_at"].is_i64()
        && old["updated_at"].is_i64()
        && old["spec"] == json!(spec)
        && old
            .get("memory_estimate_bytes")
            .and_then(|value| value.as_u64())
            == estimate
}

pub(crate) fn dag_definition(
    spec: &opencoder_dag::DagSpec,
    previous: Option<&Value>,
    now: i64,
    estimate: Option<u64>,
) -> Value {
    // Legacy definitions have no timestamps; their first save starts tracking
    // them. Client-supplied timestamps never override server-owned metadata.
    let created_at = previous
        .and_then(|value| value["created_at"].as_i64())
        .unwrap_or(now);
    let updated_at = previous
        .and_then(|value| value["updated_at"].as_i64())
        .map_or(now, |last| now.max(last.saturating_add(1)));
    let mut definition = json!({
        "id": spec.name, "name": spec.name, "spec": spec,
        "created_at": created_at, "updated_at": updated_at,
    });
    // Omitted when undeclared so legacy envelopes keep their exact shape.
    if let Some(estimate) = estimate {
        definition["memory_estimate_bytes"] = json!(estimate);
    }
    definition
}

/// Resolve immutable global definitions before placement. Node-side validation
/// checks installed resources and execution credentials before acceptance.
pub async fn resolve(
    state: &AppState,
    request: &CreateExecution,
) -> Result<Option<Value>, RpcReply> {
    let fail = |e: anyhow::Error| RpcReply::error(500, format!("definition: {e:#}"));
    let mut definition = match request.kind {
        ExecutionKind::Brain => {
            if request.input["schema_version"]
                == opencoder_core::brain::layered::LAYERED_SCHEMA_VERSION
            {
                let layered: opencoder_core::brain::layered::LayeredRequest =
                    serde_json::from_value(request.input["layered_request"].clone())
                        .map_err(|e| RpcReply::error(400, format!("layered request: {e}")))?;
                opencoder_brain::layered::validate_request(&layered)
                    .map_err(|e| RpcReply::error(400, e.to_string()))?;
                return Ok(Some(request.input.clone()));
            }
            return Err(RpcReply::error(409, "unsupported brain schema; expected 4"));
        }
        ExecutionKind::Team | ExecutionKind::Dag => {
            if request.kind == ExecutionKind::Team && request.target.as_deref() == Some("system") {
                return Err(RpcReply::error(400, "system team execution is retired"));
            }
            if let Some(value) = request.input.get("definition") {
                Some(value.clone())
            } else {
                let target = request
                    .target
                    .as_deref()
                    .ok_or_else(|| RpcReply::error(400, "target required"))?;
                Some(
                    state
                        .fleet
                        .definition(request.kind.prefix(), target)
                        .await
                        .map_err(fail)?
                        .ok_or_else(|| RpcReply::error(404, "definition not found"))?,
                )
            }
        }
        ExecutionKind::System => {
            return Err(RpcReply::error(
                400,
                "system team execution is retired; use explicit node maintenance",
            ))
        }
        ExecutionKind::Todos => {
            if let Some(spec) = request.input.get("spec") {
                Some(spec.clone())
            } else {
                let target = request
                    .target
                    .as_deref()
                    .ok_or_else(|| RpcReply::error(400, "template/version target required"))?;
                let (name, version) = target
                    .split_once('/')
                    .ok_or_else(|| RpcReply::error(400, "target must be template/version"))?;
                opencoder_core::validate_share_name(name).map_err(|e| RpcReply::error(400, e))?;
                opencoder_core::validate_share_name(version)
                    .map_err(|e| RpcReply::error(400, e))?;
                let (_, root) = crate::api_todo_util::share_root(&state.workdir)
                    .await
                    .map_err(fail)?;
                Some(
                    super::template::snapshot(&root, name, version)
                        .map_err(|e| RpcReply::error(400, format!("template: {e:#}")))?,
                )
            }
        }
        ExecutionKind::Project => {
            let todo_id = request
                .target
                .as_deref()
                .ok_or_else(|| RpcReply::error(400, "project todo target required"))?;
            let todo = state
                .projects
                .get_todo(todo_id)
                .await
                .map_err(fail)?
                .ok_or_else(|| RpcReply::error(404, "todo not found"))?;
            let (goals, milestones) = state
                .ontology_snapshot_cache
                .load_project_scopes(state)
                .await
                .map_err(|e| RpcReply::error(500, format!("definition: {e}")))?;
            Some(json!({"todo":todo,"goals":*goals,"milestones":*milestones}))
        }
        ExecutionKind::Agent | ExecutionKind::Maintenance | ExecutionKind::Operator => None,
    };
    if let Some(value) = definition.as_mut() {
        match request.kind {
            ExecutionKind::Team => {
                let mut team = serde_json::from_value::<TeamDefinition>(value.clone())
                    .map_err(|e| RpcReply::error(400, e.to_string()))?;
                team.validate().map_err(|e| RpcReply::error(400, e))?;
                // Capabilities are control-plane state, not user input: the
                // pinned definition freezes each member agent's bound
                // capability summaries (empty when the agent has none).
                let groups = super::brain::agent_capability_groups(state)
                    .await
                    .map_err(fail)?;
                for member in &mut team.members {
                    member.capabilities = groups
                        .iter()
                        .find(|(agent, _)| *agent == member.agent)
                        .map(|(_, capabilities)| {
                            capabilities
                                .iter()
                                .filter_map(|c| c["summary"].as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                }
                *value = serde_json::to_value(&team)
                    .map_err(|e| RpcReply::error(500, format!("definition: {e}")))?;
            }
            ExecutionKind::Dag => {
                let spec =
                    serde_json::from_value(value.get("spec").cloned().unwrap_or(value.clone()))
                        .map_err(|e| RpcReply::error(400, format!("DAG: {e}")))?;
                opencoder_dag::validate(&spec).map_err(|e| RpcReply::error(400, e.join("; ")))?;
            }
            ExecutionKind::Todos => {
                let spec = serde_json::from_value(value.clone())
                    .map_err(|e| RpcReply::error(400, format!("workflow: {e}")))?;
                opencoder_todos::domain::validate_spec(&spec)
                    .map_err(|e| RpcReply::error(400, e.to_string()))?;
            }
            _ => {}
        }
    }
    Ok(definition)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> opencoder_dag::DagSpec {
        opencoder_dag::decode_spec(&json!({"name": "d", "steps": [
            {"name": "s", "kind": {"type": "binary", "resource": "tool"}}]}))
        .unwrap()
    }

    #[test]
    fn dag_envelope_carries_the_estimate_only_when_declared() {
        let spec = spec();
        let gib = 1u64 << 30;
        let bare = dag_definition(&spec, None, 1_000, None);
        assert!(bare.get("memory_estimate_bytes").is_none());
        let declared = dag_definition(&spec, None, 1_000, Some(2 * gib));
        assert_eq!(declared["spec"], json!(spec));
        assert_eq!(declared["memory_estimate_bytes"], json!(2 * gib));
        // Only a save that changes nothing is a no-op: a new or cleared
        // estimate counts as an edit even with an identical spec.
        assert!(dag_unchanged(&declared, &spec, Some(2 * gib)));
        assert!(dag_unchanged(&bare, &spec, None));
        assert!(!dag_unchanged(&declared, &spec, Some(3 * gib)));
        assert!(!dag_unchanged(&declared, &spec, None));
        // Editing just the estimate keeps creation time and moves update time.
        let edited = dag_definition(&spec, Some(&declared), 1_005, Some(3 * gib));
        assert_eq!(edited["created_at"], declared["created_at"]);
        assert_eq!(edited["updated_at"], json!(1_005));
        assert_eq!(edited["memory_estimate_bytes"], json!(3 * gib));
    }
}

use crate::AppState;
use opencoder_core::{fleet::*, message::now_ms};
use opencoder_store::fleet::handoff::dispatch_key;
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub async fn submit(state: &Arc<AppState>, request: CreateExecution) -> RpcReply {
    submit_private(state, request, None).await
}

pub(crate) async fn submit_private(
    state: &Arc<AppState>,
    request: CreateExecution,
    private_context: Option<PrivateExecutionContext>,
) -> RpcReply {
    submit_mode(state, request, private_context, false).await
}

pub(crate) async fn dispatch_queued(
    state: &Arc<AppState>,
    request: CreateExecution,
    private_context: Option<PrivateExecutionContext>,
) -> RpcReply {
    submit_mode(state, request, private_context, true).await
}

async fn submit_mode(
    state: &Arc<AppState>,
    request: CreateExecution,
    private_context: Option<PrivateExecutionContext>,
    dispatch_resources: bool,
) -> RpcReply {
    if let Err(error) = opencoder_core::brain::execution_io_version(&request.input) {
        return RpcReply::error(400, error.to_string());
    }
    if let Err(message) = super::private_context::validate(&request, private_context.as_ref()) {
        return RpcReply::error(400, message);
    }
    if request.kind == ExecutionKind::System {
        return RpcReply::error(
            400,
            "system team execution is retired; use explicit node maintenance",
        );
    }
    if request.kind == ExecutionKind::Project
        && request.id != format!("project-{}", request.target.as_deref().unwrap_or(""))
    {
        return RpcReply::error(
            400,
            "project execution id must be project-<todo id> to preserve plan/act affinity",
        );
    }
    // Agent-kind sessions carry the workflow-declared `how_append` payload
    // as a DAG agent step. When the chat creates a fresh Agent session, the
    // first prompt is also the initial how entry; validate that derived value
    // here so an oversized request fails before placement.
    if request.kind == ExecutionKind::Agent {
        let text = match request.input.get("how_append") {
            None | Some(Value::Null) => request.input.get("prompt").and_then(Value::as_str),
            Some(Value::String(text)) => Some(text.as_str()),
            Some(other) => {
                return RpcReply::error(400, format!("how_append must be a string, got {other}"));
            }
        };
        if let Some(text) = text {
            if text.len() > opencoder_dag::spec::MAX_HOW_APPEND_BYTES {
                return RpcReply::error(
                    400,
                    format!(
                        "how_append exceeds {} bytes (got {})",
                        opencoder_dag::spec::MAX_HOW_APPEND_BYTES,
                        text.len()
                    ),
                );
            }
        }
    }
    if let Err(error) = request.validate() {
        return RpcReply::error(400, error);
    }
    if request.kind == ExecutionKind::Brain
        && serde_json::to_vec(&request.input)
            .is_ok_and(|bytes| bytes.len() + 4096 > MAX_FRAME_BYTES)
    {
        return RpcReply::error(413, "Brain frozen request exceeds transport capacity; reduce plan inputs or capability definitions before starting");
    }
    match submit_inner(state, request, private_context, dispatch_resources).await {
        Ok(reply) => reply,
        Err(error) => RpcReply::error(500, format!("submit execution: {error:#}")),
    }
}

/// Optional placement hint on the resolved execution definition: the bytes the
/// run is expected to need. Absent or `null` means "no memory constraint";
/// a malformed value is refused before any node is selected.
pub(crate) fn memory_estimate_bytes(definition: Option<&Value>) -> Result<Option<u64>, RpcReply> {
    let Some(value) = definition.and_then(|d| d.get("memory_estimate_bytes")) else {
        return Ok(None);
    };
    match value.as_u64() {
        Some(bytes) => Ok(Some(bytes)),
        None if value.is_null() => Ok(None),
        None => Err(RpcReply::error(
            400,
            "definition memory_estimate_bytes must be a non-negative integer",
        )),
    }
}

async fn submit_inner(
    state: &Arc<AppState>,
    request: CreateExecution,
    private_context: Option<PrivateExecutionContext>,
    dispatch_resources: bool,
) -> anyhow::Result<RpcReply> {
    let started = Instant::now();
    let catalog_lock = match crate::catalog_guard::read_lock(state).await {
        Ok(lock) => lock,
        Err(reply) => return Ok(reply),
    };
    let _request_lock = state.fleet.request_lock("execution", &request.id).await?;
    let key = dispatch_key(&request).to_owned();
    if opencoder_core::brain::EXECUTION_IO_WRITER_VERSION == 0
        && request.kind == ExecutionKind::Brain
        && opencoder_core::brain::execution_io_version(&request.input)? != 0
        && request.input["layered_request"]["parent"].is_null()
        && state.fleet.receipt("execution", &key).await?.is_none()
    {
        return Ok(RpcReply::error(
            409,
            "reader bridge does not admit new execution IO roots; enable the writer release first",
        ));
    }
    let fingerprint = if private_context.is_some() {
        opencoder_core::token_hash(&serde_json::to_string(&(&request, &private_context))?)
    } else {
        opencoder_core::token_hash(&serde_json::to_string(&request)?)
    };
    if !state
        .fleet
        .claim_request("execution", &key, &fingerprint)
        .await?
    {
        return Ok(RpcReply::error(
            409,
            "execution id already used with different input",
        ));
    }
    if let Some(receipt) = state.fleet.receipt("execution", &key).await? {
        if matches!(receipt.phase.as_str(), "accepted" | "rejected") {
            return Ok(serde_json::from_value(receipt.payload)?);
        }
    }
    let mut frozen = state.fleet.assignment(&request.id).await?;
    if let Some(old) = &frozen {
        if old.request != request || old.private_context != private_context {
            let rejected = state
                .fleet
                .receipt("execution", dispatch_key(&old.request))
                .await?
                .is_some_and(|receipt| receipt.phase == "rejected");
            if request.kind != ExecutionKind::Project || !rejected {
                return Ok(RpcReply::error(
                    409,
                    "previous execution dispatch is unresolved or accepted",
                ));
            }
            frozen = None;
        }
    }
    let (_permit, assignment) = if let Some(assignment) = frozen {
        (None, assignment)
    } else {
        if let Some(reply) =
            crate::catalog_guard::validate_value(state, &serde_json::to_value(&request)?).await?
        {
            return Ok(reply);
        }
        let _gate = state.placement.lock().await;
        let permit = match state.admission.enter().await {
            Ok(permit) => permit,
            Err(error) => return Ok(RpcReply::error(503, error)),
        };
        if let Some(index) = state.fleet.index(&request.id).await? {
            if index.kind != request.kind {
                return Ok(RpcReply::error(
                    409,
                    "execution id is already assigned to another kind",
                ));
            }
            if request
                .node_id
                .as_deref()
                .is_some_and(|node| node != index.node_id)
            {
                return Ok(RpcReply::error(
                    409,
                    "execution is already assigned to another node",
                ));
            }
            // The node compares the original request and returns its durable
            // acceptance. A newer definition must not replace its snapshot.
            let definition = if request.kind == ExecutionKind::Project || private_context.is_some()
            {
                match crate::api::catalog::resolve(state, &request).await {
                    Ok(definition) => definition,
                    Err(reply) => return Ok(reply),
                }
            } else {
                None
            };
            let assignment = Assignment {
                private_context: private_context.clone(),
                runtime: crate::api::settings::registered::snapshot(state).await?,
                codex: crate::api::settings::codex(state).await?,
                index,
                request,
                definition,
            };
            (Some(permit), assignment)
        } else {
            let definition = match crate::api::catalog::resolve(state, &request).await {
                Ok(definition) => definition,
                Err(reply) => return Ok(reply),
            };
            // Validated before the selection loop: the estimate is a hard
            // placement constraint for every candidate considered below.
            let estimate_bytes = match memory_estimate_bytes(definition.as_ref()) {
                Ok(estimate) => estimate,
                Err(reply) => return Ok(reply),
            };
            let mut nodes = Vec::new();
            for node in state.hub.views().await {
                if state.admission.node_allowed(&node).await {
                    nodes.push(node);
                }
            }
            let mut incompatibilities = Vec::new();
            let mut capacity_rejected = false;
            let node = loop {
                let Some(node) = select_queue_node(
                    &nodes,
                    request.kind,
                    request.node_id.as_deref(),
                    now_ms(),
                    estimate_bytes,
                )
                .cloned() else {
                    return Ok(RpcReply::error(
                        if capacity_rejected { 413 } else { 503 },
                        if incompatibilities.is_empty() {
                            "no ready online node can accept this execution".to_string()
                        } else {
                            format!(
                                "no ready compatible node can accept this execution: {}",
                                incompatibilities.join("; ")
                            )
                        },
                    ));
                };
                let action = request.input.get("_brain").and_then(|b| b.get("action"));
                let mut required = super::capabilities::required(&request, definition.as_ref());
                if private_context.is_some() {
                    required.push(opencoder_core::fleet::private_files::CAPABILITY);
                }
                if action.is_some() || !required.is_empty() {
                    if let Err(reply) = super::capabilities::probe(
                        state,
                        &node.registration.id,
                        ExecutionRef {
                            id: request.id.clone(),
                            kind: request.kind,
                        },
                        super::capabilities::probe_input(&request),
                        &required,
                    )
                    .await
                    {
                        capacity_rejected |= reply.status == 413;
                        incompatibilities.push(format!("{}: {}", node.registration.id, reply.body));
                        nodes.retain(|n| n.registration.id != node.registration.id);
                        continue;
                    }
                }
                break node;
            };
            let index = ExecutionIndex {
                id: request.id.clone(),
                created_at: now_ms(),
                kind: request.kind,
                node_id: node.registration.id.clone(),
                status: ExecutionStatus::Pending,
            };
            let assignment = Assignment {
                private_context: private_context.clone(),
                runtime: crate::api::settings::registered::snapshot(state).await?,
                codex: crate::api::settings::codex(state).await?,
                index,
                request,
                definition,
            };
            (Some(permit), assignment)
        }
    };
    if let Err(message) = super::private_context::validate_definition(
        assignment.private_context.as_ref(),
        assignment.definition.as_ref(),
    ) {
        return Ok(RpcReply::error(409, message));
    }
    if assignment.request.kind == ExecutionKind::Brain
        && serde_json::to_vec(&assignment)?.len() + 4096 > MAX_FRAME_BYTES
    {
        return Ok(RpcReply::error(413, "Brain assignment exceeds transport capacity; reduce frozen inputs or configuration before starting"));
    }
    if let Err(error) =
        crate::api::resource_admission::providers::freeze(state, &assignment.request).await
    {
        return Ok(RpcReply::error(400, error.to_string()));
    }
    let mut assignment = assignment;
    let mut frozen_operator: Option<OperatorSpec> = None;
    if assignment.request.kind == ExecutionKind::Operator {
        if let Some(op_id) = assignment.request.operator_id().map(str::to_owned) {
            let _ = state
                .fleet
                .ensure_root_operator(&assignment.index.node_id)
                .await;
            let Some(spec) = state.fleet.get_operator(&op_id).await? else {
                return Ok(RpcReply::error(404, format!("operator not found: {op_id}")));
            };
            if spec.node_id != assignment.index.node_id {
                return Ok(RpcReply::error(400, "operator belongs to a different node"));
            }
            if !spec.enabled {
                return Ok(RpcReply::error(
                    409,
                    format!("operator '{}' is disabled", spec.name),
                ));
            }
            if let Some(ref err) = spec.health_error {
                return Ok(RpcReply::error(
                    409,
                    format!("operator '{}' is unhealthy: {err}", spec.name),
                ));
            }
            assignment.set_operator_spec(&spec)?;
            frozen_operator = Some(spec);
        }
    }
    let managed = assignment.request.input.get("_resource_request").is_some();
    if !managed {
        // Keep ordinary admission's reservation before persistence so other
        // submissions cannot select the same capacity while this write waits.
        state.hub.reserve(&assignment.index).await;
    }
    state
        .fleet
        .prepare_assignment(&assignment, &fingerprint)
        .await?;
    if let Some(ref spec) = frozen_operator {
        state
            .fleet
            .bind_execution_operator(
                &assignment.index.id,
                &spec.id,
                &assignment.index.node_id,
                assignment.index.created_at,
            )
            .await?;
    }
    // The durable assignment now protects every referenced definition/resource.
    drop(catalog_lock);
    // Pending resource admission is durable in the existing dispatch outbox.
    // No node slot or process is started until the external authority grants it.
    if managed && !dispatch_resources {
        return Ok(RpcReply {
            status: 202,
            body: serde_json::to_value(&assignment.index)?,
        });
    }
    match crate::api::resource_admission::ready(state, &assignment).await {
        Ok(true) => {}
        Ok(false) => {
            return Ok(RpcReply {
                status: 202,
                body: serde_json::to_value(&assignment.index)?,
            })
        }
        Err(error) => {
            tracing::warn!(id=%assignment.index.id, %error, "resource admission waiting; assignment retained");
            return Ok(RpcReply {
                status: 202,
                body: serde_json::to_value(&assignment.index)?,
            });
        }
    }
    if managed {
        state.hub.reserve(&assignment.index).await;
    }
    let prepared_at = Instant::now();
    let index = assignment.index.clone();
    let mut reply = state
        .hub
        .call(
            &index.node_id,
            NodeOperation::Create {
                assignment: assignment.clone(),
            },
        )
        .await;
    if reply.status == 428 {
        let definition = match crate::api::catalog::resolve(state, &assignment.request).await {
            Ok(definition) => definition,
            Err(reply) => return Ok(reply),
        };
        if let Err(message) = super::private_context::validate_definition(
            assignment.private_context.as_ref(),
            definition.as_ref(),
        ) {
            return Ok(RpcReply::error(409, message));
        }
        state.hub.reserve(&index).await;
        reply = state
            .hub
            .call(
                &index.node_id,
                NodeOperation::Create {
                    assignment: Assignment {
                        private_context: private_context.clone(),
                        definition,
                        ..assignment
                    },
                },
            )
            .await;
    }
    let node_reply_at = Instant::now();
    if (200..300).contains(&reply.status) {
        let accepted: ExecutionIndex = serde_json::from_value(reply.body.clone())?;
        if accepted.id != index.id
            || accepted.node_id != index.node_id
            || accepted.created_at != index.created_at
            || accepted.kind != index.kind
        {
            anyhow::bail!("invalid node acceptance");
        }
        let reply = RpcReply {
            status: 202,
            body: {
                let mut body = serde_json::to_value(accepted)?;
                if index.kind == ExecutionKind::Project {
                    if let Some(id) = reply.body.get("run_id") {
                        body["run_id"] = id.clone();
                    }
                }
                body
            },
        };
        state
            .fleet
            .finish_dispatch(&key, &fingerprint, &reply)
            .await?;
        if started.elapsed() > Duration::from_millis(500) {
            tracing::warn!(
                execution_id = %index.id,
                preparation_ms = prepared_at.duration_since(started).as_millis(),
                node_reply_ms = node_reply_at.duration_since(prepared_at).as_millis(),
                settlement_ms = node_reply_at.elapsed().as_millis(),
                "slow execution admission"
            );
        }
        return Ok(reply);
    }
    // The socket settles actual replies and complete reports own status. A
    // timeout/disconnect retains the prepared dispatch because the node may
    // have accepted it. Conversation indexes wait for a reply or node report.
    if (400..500).contains(&reply.status) && !matches!(reply.status, 408 | 425 | 428 | 429) {
        state
            .fleet
            .save_receipt(
                "execution",
                &key,
                &opencoder_store::fleet::handoff::Receipt {
                    fingerprint,
                    phase: "rejected".into(),
                    payload: serde_json::to_value(&reply)?,
                },
            )
            .await?;
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::memory_estimate_bytes;
    use serde_json::json;

    #[test]
    fn absent_or_null_estimate_declares_no_memory_constraint() {
        assert!(matches!(memory_estimate_bytes(None), Ok(None)));
        assert!(matches!(
            memory_estimate_bytes(Some(&json!({"id": "definition"}))),
            Ok(None)
        ));
        assert!(matches!(
            memory_estimate_bytes(Some(&json!({"memory_estimate_bytes": null}))),
            Ok(None)
        ));
    }

    #[test]
    fn integer_estimate_is_forwarded_in_bytes() {
        for bytes in [0u64, 1, 1 << 30, u64::MAX] {
            let definition = json!({"memory_estimate_bytes": bytes});
            assert_eq!(
                memory_estimate_bytes(Some(&definition)).unwrap(),
                Some(bytes)
            );
        }
    }

    #[test]
    fn malformed_estimate_is_a_400_before_any_selection() {
        for bad in [
            json!(-1),
            json!(1.5),
            json!("1024"),
            json!(true),
            json!([1]),
            json!({}),
        ] {
            let definition = json!({"memory_estimate_bytes": bad});
            let reply = memory_estimate_bytes(Some(&definition)).unwrap_err();
            assert_eq!(reply.status, 400, "{bad}");
            assert_eq!(
                reply.body["error"],
                json!("definition memory_estimate_bytes must be a non-negative integer")
            );
        }
    }
}

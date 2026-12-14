//! Existing conversation UI uses these adapters; every operation is node-owned.
use super::{error_400, error_404, error_500, response};
use crate::AppState;
use axum::{
    extract::{Query, Request, State},
    response::Response,
    Extension, Json,
};
use futures::StreamExt;
use opencoder_core::fleet::*;
use opencoder_core::identity::Identity;
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

#[derive(Debug, Default, serde::Deserialize)]
pub struct SessionKindQuery {
    pub kind: Option<String>,
    /// Optional Operator filter (ID or node-scoped name) for dialog/session lists.
    pub operator_id: Option<String>,
    /// Read-only preview for the destructive compat dialogs endpoint. The
    /// flag is ignored by list routes and never changes the default lane.
    pub dry_run: Option<bool>,
}

/// The chat page's optional `kind` selector: default stays `operator`,
/// `agent` launches the same session executor without the operator
/// preamble. Every other value is a client error — dag/team/... keep
/// their dedicated routes instead of this session surface.
fn requested_kind(body: &Value) -> Result<ExecutionKind, String> {
    match body["kind"].as_str() {
        None | Some("operator") => Ok(ExecutionKind::Operator),
        Some("agent") => Ok(ExecutionKind::Agent),
        Some(other) => Err(format!(
            "unsupported session kind {other:?}: use operator or agent"
        )),
    }
}

pub(crate) fn requested_query_kind(value: Option<&str>) -> Result<ExecutionKind, String> {
    match value {
        None | Some("operator") => Ok(ExecutionKind::Operator),
        Some("agent") => Ok(ExecutionKind::Agent),
        Some(other) => Err(format!(
            "unsupported session kind {other:?}: use operator or agent"
        )),
    }
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    identity: Option<Extension<Identity>>,
    Json(mut body): Json<Value>,
) -> Response {
    let kind = match requested_kind(&body) {
        Ok(kind) => kind,
        Err(error) => return error_400(error),
    };
    if let Err(error) = opencoder_core::image_input::validate_images_json(body.get("images")) {
        return error_400(error);
    }
    let requested_node = body["node_id"].as_str().map(str::to_owned);
    let requested_op = body["operator_id"].as_str().map(str::to_owned);
    let resolved_op = match super::operators::resolve_for_session_create(
        &state,
        &identity,
        kind,
        requested_node.as_deref(),
        requested_op.as_deref(),
    )
    .await
    {
        Ok(spec) => spec,
        Err(reply) => return response(reply),
    };
    let effective_node = resolved_op
        .as_ref()
        .map(|spec| spec.node_id.clone())
        .or(requested_node);
    if let Some(ref spec) = resolved_op {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("operator_id".into(), json!(spec.id));
            obj.insert("node_id".into(), json!(spec.node_id));
        }
    }
    let id = body["id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}-{}", kind.prefix(), ulid::Ulid::new()));
    let request = CreateExecution {
        id: id.clone(),
        kind,
        target: body["agent"].as_str().map(str::to_owned),
        input: body.clone(),
        node_id: effective_node,
    };
    let reply = super::executions::submit(&state, request).await;
    if reply.status != 202 {
        return response(reply);
    }
    let mut out = json!({"id": id, "execution": reply.body});
    if let Some(spec) = resolved_op {
        out["operator_id"] = json!(spec.id);
    }
    response(RpcReply::ok(out))
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SessionKindQuery>,
) -> Response {
    let kind = match requested_query_kind(query.kind.as_deref()) {
        Ok(kind) => kind,
        Err(error) => return error_400(error),
    };
    match summaries(&state, None, kind, query.operator_id.as_deref()).await {
        Ok(sessions) => response(RpcReply::ok(json!({"sessions":sessions}))),
        Err(e) => error_500(e.to_string()),
    }
}
pub async fn summaries(
    state: &Arc<AppState>,
    node: Option<&str>,
    kind: ExecutionKind,
    operator_filter: Option<&str>,
) -> anyhow::Result<Vec<Value>> {
    // Operator and Agent are separate conversation lanes. The caller chooses
    // one kind; no other execution family can leak into either lane.
    let indexes = match operator_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(op_ref) => match super::operators::resolve_filter_id(state, node, op_ref).await? {
            Some(op_id) => {
                let mut rows = state
                    .fleet
                    .indexes_by_operator(&op_id, Some(kind), 500)
                    .await?;
                if let Some(node_id) = node {
                    rows.retain(|ix| ix.node_id == node_id);
                }
                rows
            }
            None => Vec::new(),
        },
        None => state.fleet.indexes(node, Some(kind), 500).await?,
    };
    let ids: Vec<String> = indexes.iter().map(|ix| ix.id.clone()).collect();
    let op_map = std::sync::Arc::new(state.fleet.execution_operators_map(&ids).await?);
    // Filter internal indexes before waking historical runtimes. Bound detail
    // reads while preserving index order, so hundreds of dialogs do not add
    // their round-trip latency serially on every sidebar refresh.
    let rows = futures::stream::iter(
        indexes
            .into_iter()
            .filter(|index| index.kind != ExecutionKind::Agent || index.id.starts_with("agent-")),
    )
    .map(|index| {
        let op_map = op_map.clone();
        async move {
            let reply = state
                .hub
                .call(
                    &index.node_id,
                    NodeOperation::Command {
                        execution: index.execution_ref(),
                        command: ExecutionCommand {
                            action: "summary".into(),
                            input: Value::Null,
                        },
                    },
                )
                .await;
            let mut meta = reply.body.clone();
            if reply.status != 200 || !meta.is_object() {
                meta = json!({
                    "id": index.id,
                    "created_at": index.created_at,
                    "status": index.status,
                    "detail_error": reply.body
                });
            }
            if !visible_chat_session(index.kind, &meta) {
                return None;
            }
            meta["kind"] = json!(index.kind);
            meta["execution_ref"] = json!({"id":index.id,"kind":index.kind});
            meta["node_id"] = json!(index.node_id);
            if let Some(op_id) = op_map.get(&index.id) {
                meta["operator_id"] = json!(op_id);
            }
            Some(meta)
        }
    })
    .buffered(16)
    .filter_map(futures::future::ready)
    .collect()
    .await;
    Ok(rows)
}

/// Agent child sessions are execution details, not top-level chat rows. The
/// title check keeps pre-marker DAG rows hidden while task_type handles new
/// DAG and subagent records. Missing metadata remains visible as a degraded
/// row for backward-compatible nodes.
pub(crate) fn visible_chat_session(kind: ExecutionKind, meta: &Value) -> bool {
    if kind != ExecutionKind::Agent {
        return true;
    }
    // Public Agent executions are created through CreateExecution and carry
    // the stable `agent-` prefix. DAG/subagent children use ULIDs; keeping
    // this identity fence also hides stale internal indexes whose detail was
    // already removed and therefore cannot expose task_type metadata.
    if !meta["id"]
        .as_str()
        .is_some_and(|id| id.starts_with("agent-"))
    {
        return false;
    }
    if matches!(meta["task_type"].as_str(), Some("subagent" | "agent_step")) {
        return false;
    }
    !meta["title"]
        .as_str()
        .is_some_and(|title| title.starts_with("dag/"))
}

pub(crate) async fn visible_dialog_ids(
    state: &Arc<AppState>,
    node: &str,
    kind: ExecutionKind,
    operator_filter: Option<&str>,
) -> anyhow::Result<HashSet<String>> {
    Ok(summaries(state, Some(node), kind, operator_filter)
        .await?
        .into_iter()
        .filter_map(|row| row["id"].as_str().map(str::to_owned))
        .collect())
}

pub async fn relay(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_string();
    let Some(rest) = path.strip_prefix("/api/sessions/") else {
        return error_404("route not found");
    };
    let (id, tail) = rest.split_once('/').unwrap_or((rest, ""));
    if !valid_id(id) || tail.contains("..") {
        return error_400("invalid session path");
    }
    let tail = match request.uri().query() {
        Some(query) => format!("{tail}?{query}"),
        None => tail.into(),
    };
    let bytes = match axum::body::to_bytes(request.into_body(), MAX_IMAGE_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => return error_400(error.to_string()),
    };
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(body) => body,
            Err(error) => return error_400(error.to_string()),
        }
    };
    // Reject invalid/oversized image attachments at the control plane before
    // pushing up to 36 MiB across the fleet WebSocket to the node.
    let route = tail.split('?').next().unwrap_or("");
    if method == "POST" && matches!(route, "prompt" | "steer") {
        if let Err(error) = opencoder_core::image_input::validate_images_json(body.get("images")) {
            return error_400(error);
        }
    }
    let command = ExecutionCommand {
        action: "http".into(),
        input: json!({"method":method,"tail":tail,"body":body}),
    };
    if method == "DELETE" && route.is_empty() {
        let existing = match state.fleet.index(id).await {
            Ok(index) => index,
            Err(error) => return error_500(error.to_string()),
        };
        if let Some(ref index) = existing {
            if !matches!(index.kind, ExecutionKind::Operator | ExecutionKind::Agent) {
                return error_400("session operation requires a session id");
            }
        }
        let reply = super::executions::command_id(&state, id, command).await;
        let deletable =
            (200..300).contains(&reply.status) || (reply.status == 404 && existing.is_some());
        if deletable {
            if let Err(error) = state.fleet.delete_session_index(id).await {
                return error_500(error.to_string());
            }
            return response(RpcReply::ok(json!({"ok": true, "id": id})));
        }
        return response(reply);
    }
    response(super::executions::command_id(&state, id, command).await)
}

#[cfg(test)]
mod tests {
    use super::visible_chat_session;
    use opencoder_core::fleet::ExecutionKind;
    use serde_json::json;

    #[test]
    fn agent_lane_hides_internal_task_types_and_legacy_dag_titles() {
        assert!(visible_chat_session(
            ExecutionKind::Agent,
            &json!({"id":"agent-top-level","title":"top-level","task_type":"parent"})
        ));
        assert!(!visible_chat_session(
            ExecutionKind::Agent,
            &json!({"id":"agent-child","title":"child","task_type":"subagent"})
        ));
        assert!(!visible_chat_session(
            ExecutionKind::Agent,
            &json!({"id":"01M2DAG","title":"dag/run/step","task_type":"parent"})
        ));
        assert!(visible_chat_session(
            ExecutionKind::Agent,
            &json!({"id":"agent-degraded"})
        ));
        assert!(!visible_chat_session(
            ExecutionKind::Agent,
            &json!({"id":"01M2INTERNAL"})
        ));
        assert!(visible_chat_session(
            ExecutionKind::Operator,
            &json!({"title":"dag/run/step","task_type":"agent_step"})
        ));
    }
}

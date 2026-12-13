//! `NodeOperation::Maintenance` handlers for node-side Operator lifecycle:
//! `operator_provision`, `operator_update`, `operator_delete`, `operator_status`,
//! and `operators_status`.

use super::{builtin_root_status, node_operators_report, persistent_user};
use crate::Worker;
use anyhow::Result;
use opencoder_core::fleet::{
    root_operator_id, DeleteOperatorRequest, ExecutionCommand, ProvisionOperatorRequest, RpcReply,
    UpdateOperatorRequest,
};
use serde_json::{json, Value};

/// Returns `Some(reply)` when `command.action` is an Operator maintenance action,
/// or `None` so callers fall through to general maintenance routing.
pub(crate) async fn handle(
    worker: &Worker,
    command: &ExecutionCommand,
) -> Result<Option<RpcReply>> {
    match command.action.as_str() {
        "operators_status" => Ok(Some(RpcReply::ok(json!(node_operators_report(
            &worker.inner.registration.id
        ))))),
        "operator_status" => Ok(Some(handle_status(worker, &command.input).await?)),
        "operator_provision" => Ok(Some(handle_provision(worker, &command.input).await?)),
        "operator_update" => Ok(Some(handle_update(&command.input).await?)),
        "operator_delete" => Ok(Some(handle_delete(worker, &command.input).await?)),
        _ => Ok(None),
    }
}

async fn handle_status(worker: &Worker, input: &Value) -> Result<RpcReply> {
    let node_id = worker.inner.registration.id.clone();
    let role = input["role"].as_str().unwrap_or("");
    let linux_username = input["linux_username"].as_str().unwrap_or("").to_owned();
    let id = input["id"].as_str().unwrap_or("").to_owned();
    let home_dir = input["home_dir"].as_str().unwrap_or("").to_owned();
    if role == "root" || linux_username == "root" || id == root_operator_id(&node_id) {
        return Ok(RpcReply::ok(builtin_root_status(
            &node_id,
            (!home_dir.is_empty()).then_some(home_dir.as_str()),
        )));
    }
    let expected_uid = input["uid"].as_u64().and_then(|v| u32::try_from(v).ok());
    let body = tokio::task::spawn_blocking(move || {
        persistent_user::status(&node_id, &id, &linux_username, expected_uid, &home_dir)
    })
    .await?;
    Ok(RpcReply::ok(body))
}

async fn handle_provision(worker: &Worker, input: &Value) -> Result<RpcReply> {
    let req: ProvisionOperatorRequest = match serde_json::from_value(input.clone()) {
        Ok(req) => req,
        Err(err) => {
            return Ok(RpcReply::error(
                400,
                format!("invalid operator_provision payload: {err}"),
            ));
        }
    };
    if req.spec.node_id != worker.inner.registration.id {
        return Ok(RpcReply::error(
            400,
            format!(
                "operator node_id '{}' does not match node '{}'",
                req.spec.node_id, worker.inner.registration.id
            ),
        ));
    }
    let res = tokio::task::spawn_blocking(move || persistent_user::provision(&req.spec)).await?;
    Ok(match res {
        Ok(ok) => RpcReply::ok(json!({
            "ok": true,
            "id": ok.id,
            "linux_username": ok.linux_username,
            "uid": ok.uid,
            "gid": ok.gid,
            "home_dir": ok.home_dir,
            "created": ok.created,
            "health_error": ok.health_error,
        })),
        Err(err) => RpcReply::error(err.status(), err.message()),
    })
}

async fn handle_update(input: &Value) -> Result<RpcReply> {
    let req: UpdateOperatorRequest = match serde_json::from_value(input.clone()) {
        Ok(req) => req,
        Err(err) => {
            return Ok(RpcReply::error(
                400,
                format!("invalid operator_update payload: {err}"),
            ));
        }
    };
    let res = tokio::task::spawn_blocking(move || persistent_user::update(&req)).await?;
    Ok(match res {
        Ok(ok) => RpcReply::ok(json!({
            "ok": true,
            "id": ok.id,
            "linux_username": ok.linux_username,
            "uid": ok.uid,
            "gid": ok.gid,
            "home_dir": ok.home_dir,
            "enabled": ok.enabled,
            "health_error": ok.health_error,
        })),
        Err(err) => RpcReply::error(err.status(), err.message()),
    })
}

async fn handle_delete(worker: &Worker, input: &Value) -> Result<RpcReply> {
    let req: DeleteOperatorRequest = match serde_json::from_value(input.clone()) {
        Ok(req) => req,
        Err(err) => {
            return Ok(RpcReply::error(
                400,
                format!("invalid operator_delete payload: {err}"),
            ));
        }
    };
    if has_active_operator_session(worker, &req.id).await? {
        return Ok(RpcReply::error(
            409,
            format!(
                "operator '{}' has active executions on node; stop them before deleting",
                req.id
            ),
        ));
    }
    let res = tokio::task::spawn_blocking(move || persistent_user::delete(&req)).await?;
    Ok(match res {
        Ok(ok) => RpcReply::ok(json!({
            "ok": true,
            "id": ok.id,
            "linux_username": ok.linux_username,
            "deleted": ok.deleted,
            "purged_home": ok.purged_home,
            "archived_home": ok.archived_home,
            "terminated_processes": ok.terminated_processes,
        })),
        Err(err) => RpcReply::error(err.status(), err.message()),
    })
}

/// Inspect `worker.inner.active` + journal records to guard against deleting an
/// Operator that currently owns a running execution on this node.
async fn has_active_operator_session(worker: &Worker, operator_id: &str) -> Result<bool> {
    let active_ids: Vec<String> = worker.inner.active.lock().await.keys().cloned().collect();
    if active_ids.is_empty() {
        return Ok(false);
    }
    let journal = worker.inner.journal.lock().await;
    for exec_id in active_ids {
        let Some(record) = journal.get(&exec_id).await? else {
            continue;
        };
        let bound_by_spec = record
            .assignment
            .operator_spec()
            .ok()
            .flatten()
            .is_some_and(|spec| spec.id == operator_id);
        let bound_by_req = record.assignment.request.operator_id() == Some(operator_id);
        if bound_by_spec || bound_by_req {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{journal::Record, lifecycle::Lifecycle, WorkerOptions};
    use opencoder_core::fleet::{
        Assignment, CreateExecution, EgressPolicy, ExecutionIndex, ExecutionKind, ExecutionStatus,
        OperatorRole, OperatorSpec,
    };
    use opencoder_llm::MockChatClient;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn delete_rejects_with_409_when_operator_has_active_session_on_node() {
        let root = tempfile::tempdir().unwrap();
        let _scope = opencoder_core::config::scoped_config_home(root.path().join("home"));
        let workdir = root.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let worker = Worker::open(
            WorkerOptions {
                name: "guard-node".into(),
                workdir,
                data_dir: root.path().join("node"),
                workflow_root: None,
                max_runs: Some(2),
                dag: false,
            },
            Some(Arc::new(MockChatClient::new())),
        )
        .await
        .unwrap();

        let op_id = format!("op-{}", ulid::Ulid::new());
        let exec_id = format!("operator-{}", ulid::Ulid::new());
        let spec = OperatorSpec {
            id: op_id.clone(),
            node_id: worker.inner.registration.id.clone(),
            name: "op-active".into(),
            role: OperatorRole::Isolated,
            linux_username: "op-active".into(),
            uid: Some(1500),
            gid: Some(1500),
            home_dir: "/home/op-active".into(),
            path_grants: vec![],
            egress_policy: EgressPolicy::DenyAll,
            enabled: true,
            health_error: None,
            created_at: 1,
            updated_at: 1,
        };
        let mut assignment = Assignment {
            private_context: None,
            runtime: None,
            codex: None,
            index: ExecutionIndex {
                id: exec_id.clone(),
                created_at: 1,
                kind: ExecutionKind::Operator,
                node_id: worker.inner.registration.id.clone(),
                status: ExecutionStatus::Running,
            },
            request: CreateExecution {
                id: exec_id.clone(),
                kind: ExecutionKind::Operator,
                target: Some("act".into()),
                input: json!({"prompt": "hi", "operator_id": op_id}),
                node_id: Some(worker.inner.registration.id.clone()),
            },
            definition: None,
        };
        assignment.set_operator_spec(&spec).unwrap();
        worker
            .inner
            .journal
            .lock()
            .await
            .save(Record {
                annotations: Value::Null,
                queue: None,
                assignment,
                result: Value::Null,
                error: None,
                events: vec![],
                lifecycle: Lifecycle::default(),
            })
            .unwrap();
        worker
            .inner
            .active
            .lock()
            .await
            .insert(exec_id, CancellationToken::new());

        let reply = handle(
            &worker,
            &ExecutionCommand {
                action: "operator_delete".into(),
                input: serde_json::to_value(DeleteOperatorRequest {
                    id: op_id,
                    linux_username: "op-active".into(),
                    home_dir: "/home/op-active".into(),
                    path_grants: vec![],
                    purge_home: false,
                })
                .unwrap(),
            },
        )
        .await
        .unwrap()
        .expect("operator_delete handled");
        assert_eq!(reply.status, 409, "{reply:?}");
    }
}

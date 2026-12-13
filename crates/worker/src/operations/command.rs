use super::query::native;
use crate::{lifecycle::StopIntent, Worker};
use anyhow::Result;
use opencoder_core::fleet::*;
use serde_json::{json, Value};

pub(super) async fn command(
    worker: &Worker,
    execution: &ExecutionRef,
    command: ExecutionCommand,
) -> Result<RpcReply> {
    if let Some(reply) = super::validate_reference(worker, execution).await? {
        return Ok(reply);
    }
    let id = execution.id.as_str();
    if matches!(command.action.as_str(), "todo-review" | "todo-rerun") {
        return super::todo::handle(worker, execution, &command.action, command.input).await;
    }
    if execution.kind == ExecutionKind::Brain {
        return crate::brain::api::handle(worker, execution, &command.action, command.input).await;
    }
    let record = worker.inner.journal.lock().await.get(id).await?;
    if record.as_ref().is_some_and(|record| {
        record.assignment.request.kind == ExecutionKind::System
            && !matches!(command.action.as_str(), "cancel" | "interrupt")
    }) {
        return Ok(RpcReply::error(
            400,
            "historical system executions only support cancel or interrupt",
        ));
    }
    if record.is_none() && matches!(command.action.as_str(), "cancel" | "interrupt") {
        if let Some(run) = worker
            .inner
            .state
            .project
            .require()?
            .projects
            .get_todo_run(id)
            .await?
        {
            if run.status.is_terminal() {
                return Ok(RpcReply::ok(json!({
                    "id": id,
                    "status": project_run_status(run.status),
                })));
            }
            let (candidates, owners): (usize, Vec<_>) = {
                let journal = worker.inner.journal.lock().await;
                let candidates: Vec<_> = journal
                    .summaries
                    .values()
                    .filter(|r| {
                        r.index.kind == ExecutionKind::Project
                            && r.target.as_deref() == Some(run.todo_id.as_str())
                    })
                    .map(|r| r.index.id.clone())
                    .collect();
                let mut owners = Vec::new();
                for candidate in &candidates {
                    if journal
                        .get(candidate)
                        .await?
                        .is_some_and(|r| r.result["active_run_id"].as_str() == Some(id))
                    {
                        owners.push(candidate.clone());
                    }
                }
                (candidates.len(), owners)
            };
            return match owners.as_slice() {
                [owner] => {
                    let intent = if command.action == "cancel" {
                        StopIntent::Cancel
                    } else {
                        StopIntent::Interrupt
                    };
                    let reply = durable_stop(worker, owner, intent).await?;
                    worker.inner.state.project.cancel(id).await?;
                    Ok(reply)
                }
                [] if candidates == 0 => Ok(RpcReply::ok(
                    json!({"cancelled":worker.inner.state.project.cancel(id).await?}),
                )),
                _ => Ok(RpcReply::error(
                    409,
                    "project run is not the current owned attempt",
                )),
            };
        }
    }
    if command.action == "project-receipt" && execution.kind == ExecutionKind::Project {
        let todo = execution.id.strip_prefix("project-").unwrap_or("");
        let action = command.input["action"].as_str().unwrap_or("");
        return Ok(
            match super::project_admission::existing(worker, todo, action, &command.input["input"])
                .await
            {
                Ok(Some(run)) => super::project_admission::receipt(worker, id, &run).await,
                Ok(None) => RpcReply::error(404, "project run not accepted"),
                Err(error) => RpcReply::error(409, error.to_string()),
            },
        );
    }
    match command.action.as_str() {
        "step-status" | "step-pause" | "step-resume" | "step-retry" | "step-fail" => {
            super::dag_control::handle(worker, id, &command.action, command.input).await
        }
        "annotate" => {
            if !command.input.is_object() || serde_json::to_vec(&command.input)?.len() > 64 * 1024 {
                return Ok(RpcReply::error(
                    400,
                    "annotations must be an object of at most 64 KiB",
                ));
            }
            let mut journal = worker.inner.journal.lock().await;
            let Some(mut record) = journal.get(id).await? else {
                return Ok(RpcReply::error(404, "execution not found"));
            };
            const OWNED: [&str; 9] = [
                "operator_environment_version",
                "operator_role",
                "operator_identity",
                "operator_id",
                "operator_home",
                "operator_workspace",
                "brain_workspace",
                "layered_artifacts",
                "execution_io_version",
            ];
            if OWNED.iter().any(|key| command.input.get(key).is_some()) {
                return Ok(RpcReply::error(
                    400,
                    "operator environment and Brain workspace are node-owned",
                ));
            }
            let mut annotations = command.input;
            for key in OWNED {
                if let Some(value) = record.annotations.get(key) {
                    annotations[key] = value.clone();
                }
            }
            record.annotations = annotations;
            journal.save(record)?;
            Ok(RpcReply::ok(json!({"ok":true})))
        }
        "summary" => match worker.inner.state.store.get_session(id).await? {
            Some(meta) => Ok(RpcReply::ok(json!(meta))),
            None => Ok(record.as_ref().map_or_else(
                || RpcReply::error(404, "session not found"),
                |record| RpcReply::ok(super::query::session::summary(record)),
            )),
        },
        "artifact" => super::artifacts::read(worker, id, command.input).await,
        "cancel" | "interrupt" => {
            if record.is_none() {
                return native(
                    worker,
                    "POST",
                    &format!("/api/sessions/{id}/interrupt"),
                    json!({}),
                )
                .await;
            }
            let intent = if command.action == "cancel" {
                StopIntent::Cancel
            } else {
                StopIntent::Interrupt
            };
            durable_stop(worker, id, intent).await
        }
        "resume" | "plan" | "execute" => super::start(worker, id, command).await,
        "steer" if execution.kind == ExecutionKind::Team => {
            let message = command.input["prompt"].as_str().unwrap_or("").trim();
            let input_id = command.input["input_id"].as_str().unwrap_or("").trim();
            if message.is_empty()
                || message.len() > 4096
                || input_id.is_empty()
                || input_id.len() > 128
            {
                return Ok(RpcReply::error(
                    400,
                    "team steer requires prompt and input_id",
                ));
            }
            let mut journal = worker.inner.journal.lock().await;
            let Some(mut record) = journal.get(id).await? else {
                return Ok(RpcReply::error(404, "team execution not found"));
            };
            if record.assignment.index.status != ExecutionStatus::Running {
                return Ok(RpcReply::error(409, "team execution is not running"));
            }
            let mut guidance = record.annotations["team_guidance"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if guidance.iter().any(|item| item["input_id"] == input_id) {
                return Ok(RpcReply::ok(json!({"accepted":true,"duplicate":true})));
            }
            if guidance.len() >= 32 {
                guidance.remove(0);
            }
            guidance.push(json!({"input_id":input_id,"message":message}));
            if !record.annotations.is_object() {
                record.annotations = json!({});
            }
            record.annotations["team_guidance"] = json!(guidance);
            journal.save(record)?;
            Ok(RpcReply::ok(json!({"accepted":true})))
        }
        "prompt" | "steer" | "queue" => {
            let mut body = command.input;
            if command.action != "prompt" {
                body["delivery"] = json!(command.action);
            }
            http(worker, id, "POST", "prompt", body).await
        }
        "http" => {
            let method = command.input["method"].as_str().unwrap_or("GET");
            let tail = command.input["tail"].as_str().unwrap_or("");
            if record.is_some() && method == "POST" && tail_path(tail) == "interrupt" {
                return durable_stop(worker, id, StopIntent::Interrupt).await;
            }
            http(worker, id, method, tail, command.input["body"].clone()).await
        }
        _ => Ok(RpcReply::error(400, "unknown execution command")),
    }
}

fn tail_path(tail: &str) -> &str {
    tail.split_once('?').map_or(tail, |(path, _)| path)
}

fn project_run_status(status: opencoder_store::ProjectTodoRunStatus) -> ExecutionStatus {
    match status {
        opencoder_store::ProjectTodoRunStatus::Running => ExecutionStatus::Running,
        opencoder_store::ProjectTodoRunStatus::Done => ExecutionStatus::Done,
        opencoder_store::ProjectTodoRunStatus::Failed => ExecutionStatus::Error,
        opencoder_store::ProjectTodoRunStatus::Cancelled => ExecutionStatus::Cancelled,
    }
}

pub(crate) async fn durable_stop(
    worker: &Worker,
    id: &str,
    intent: StopIntent,
) -> Result<RpcReply> {
    let mut timing = super::admission::timing::Timing::new(id, "stop");
    let gate = worker.lifecycle_gate(id).await;
    let _guard = gate.lock().await;
    timing.mark("lifecycle_lock");
    let cancel = worker.inner.active.lock().await.get(id).cloned();
    timing.mark("active_lookup");
    let update = {
        let mut journal = worker.inner.journal.lock().await;
        timing.mark("journal_lock");
        let update = journal.request_stop(id, intent, cancel.is_some()).await?;
        timing.mark("durable_stop");
        // Do not release and requeue behind inventory/dispatch after the
        // durable stop fence: cancellation must signal the owned process
        // before another journal user can delay it.
        if let Some(mut record) = journal
            .get(id)
            .await?
            .filter(|_| intent == StopIntent::Cancel)
        {
            let mut changed = false;
            for control in record
                .lifecycle
                .todo_reruns
                .values_mut()
                .filter(|c| c.phase == "stopping")
            {
                control.phase = "failed".into();
                control.error = Some("rerun was cancelled".into());
                control.config = None;
                changed = true;
            }
            if changed {
                journal.save(record)?;
            }
        }
        timing.mark("rerun_bookkeeping");
        if update.signal {
            cancel.as_ref().expect("active cancellation token").cancel();
            timing.mark("signal");
        }
        update
    };
    if !update.signal {
        let record = worker.inner.journal.lock().await.get(id).await?;
        if let Some(record) = record.filter(|r| r.assignment.index.kind == ExecutionKind::Project) {
            if let Some(run) = record.result["next_run_id"].as_str() {
                worker.inner.state.project.cancel(run).await?;
                worker
                    .inner
                    .state
                    .project
                    .require()?
                    .reserved
                    .lock()
                    .unwrap()
                    .remove(run);
            }
        }
    }
    opencoder_session::loop_registry::notify_change();
    Ok(RpcReply::ok(json!({"id":id,"status":update.status})))
}

async fn http(
    worker: &Worker,
    id: &str,
    method: &str,
    tail: &str,
    body: Value,
) -> Result<RpcReply> {
    if tail.contains("..")
        || tail.starts_with('/')
        || tail.contains('\\')
        || !matches!(method, "GET" | "POST" | "PATCH" | "DELETE")
    {
        return Ok(RpcReply::error(400, "invalid session operation"));
    }
    let mut _gate = worker.inner.admission.clone().lock_owned().await;
    let (mut record, legacy) = {
        let journal = worker.inner.journal.lock().await;
        (journal.get(id).await?, journal.uses_legacy(id))
    };
    if record.as_ref().is_some_and(|r| {
        !matches!(
            r.assignment.request.kind,
            ExecutionKind::Agent | ExecutionKind::Maintenance | ExecutionKind::Operator
        )
    }) {
        return Ok(RpcReply::error(
            400,
            "session operation requires a session id",
        ));
    }
    if record
        .as_ref()
        .is_some_and(|r| r.assignment.request.kind == ExecutionKind::Maintenance)
    {
        crate::maintenance_tools::install(worker, id);
    }
    if record.is_none() && method != "GET" && tail != "interrupt" {
        if method == "DELETE"
            && tail_path(tail).is_empty()
            && worker.inner.state.store.get_session(id).await?.is_none()
        {
            return Ok(RpcReply::error(404, format!("session not found: {id}")));
        }
        return Ok(RpcReply::error(
            400,
            "managed child sessions are controlled through their owning execution",
        ));
    }
    if method == "GET" {
        if let Some(reply) =
            super::query::session::before_ready(worker, id, tail_path(tail)).await?
        {
            return Ok(reply);
        }
    }
    if requires_admission(method, tail) {
        if let Some(error) = worker.admission_error() {
            return Ok(RpcReply::error(503, error));
        }
    }
    if method == "POST" && tail_path(tail) == "fork" {
        return super::fork::fork(worker, id).await;
    }
    let root = match &record {
        Some(_) if legacy => worker.inner.layout.legacy_resources_dir(id)?,
        Some(record) => worker
            .inner
            .layout
            .resources_dir(record.assignment.index.kind, id)?,
        None => worker
            .inner
            .layout
            .resources_dir(ExecutionKind::Agent, id)?,
    };
    let scope = root.exists().then_some(root);
    if method == "DELETE" && tail_path(tail).is_empty() {
        return delete_session(worker, id, scope).await;
    }
    let path = format!(
        "/api/sessions/{id}{}{}",
        if tail.is_empty() { "" } else { "/" },
        tail
    );
    let needs_monitor = method == "POST"
        && matches!(tail_path(tail), "prompt" | "compact" | "handoff")
        && !worker.inner.active.lock().await.contains_key(id);
    let permit = if needs_monitor {
        let queued = super::queue::QueuedCommand {
            tail: tail.into(),
            body: body.clone(),
        };
        if let Some(record) = record
            .as_ref()
            .filter(|r| r.assignment.index.status == ExecutionStatus::Pending)
        {
            return Ok(
                if record.queue.as_ref().and_then(|q| q.command.as_ref()) == Some(&queued) {
                    RpcReply::ok(json!({"id":id,"status":"pending"}))
                } else {
                    RpcReply::error(409, "execution already has pending work")
                },
            );
        }
        // FIFO gives earlier pending work newly freed slots. Under LIFO this
        // newest follow-up has priority, just like a freshly enqueued task.
        if worker.inner.scheduling.get().queue_order == QueueOrder::Fifo {
            _gate = super::queue::dispatch_owned(worker, _gate).await?;
        }
        match worker
            .inner
            .host_capacity
            .is_none()
            .then(|| worker.try_slot())
            .flatten()
        {
            Some(p) => Some(p),
            None => {
                let Some(mut record) = record.clone() else {
                    return Ok(RpcReply::error(409, "execution owner required"));
                };
                if !crate::lifecycle::can_start(record.assignment.index.status) {
                    return Ok(RpcReply::error(409, "execution is not continuable"));
                }
                let config =
                    super::create::prepare_record(worker, &record, &record.assignment, legacy)?;
                record.result["monitor_after"] = json!(worker
                    .inner
                    .state
                    .store
                    .events_after(id, 0)
                    .await?
                    .last()
                    .and_then(|e| e.seq)
                    .unwrap_or(0));
                let gate = worker.lifecycle_gate(id).await;
                let _guard = gate.lock().await;
                super::queue::enqueue_with_command(worker, record, config, true, Some(queued))
                    .await?;
                return Ok(RpcReply {
                    status: 202,
                    body: json!({"id":id,"status":"pending"}),
                });
            }
        }
    } else {
        None
    };
    let config = if needs_monitor {
        record
            .as_ref()
            .map(|r| super::create::prepare_record(worker, r, &r.assignment, legacy))
            .transpose()?
    } else {
        None
    };
    if needs_monitor {
        if let Some(record) = &mut record {
            let after = worker
                .inner
                .state
                .store
                .events_after(id, 0)
                .await?
                .last()
                .and_then(|e| e.seq)
                .unwrap_or(0);
            record.result["monitor_after"] = json!(after);
        }
    }
    let lifecycle_gate = if needs_monitor && record.is_some() {
        Some(worker.lifecycle_gate(id).await)
    } else {
        None
    };
    if needs_monitor && record.is_some() {
        let status = worker
            .inner
            .journal
            .lock()
            .await
            .get(id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("execution not found"))?
            .assignment
            .index
            .status;
        if !crate::lifecycle::can_start(status) {
            return Ok(RpcReply::error(409, "execution is not continuable"));
        }
    }
    let _lifecycle_guard = if let Some(gate) = &lifecycle_gate {
        Some(gate.lock().await)
    } else {
        None
    };
    let result =
        opencoder_core::agent::scope::with_root(scope, native(worker, method, &path, body)).await;
    let result = result.map(|reply| {
        if method == "GET" && matches!(tail_path(tail), "" | "messages") {
            if let Some(record) = record.as_ref() {
                return super::query::session::with_pending_work(
                    reply,
                    record.assignment.index.status,
                );
            }
        }
        reply
    });
    if result
        .as_ref()
        .is_ok_and(|reply| (200..300).contains(&reply.status))
    {
        if let (Some(permit), Some(record)) = (permit, record) {
            let outcome = super::create::launch_locked(
                worker.clone(),
                record,
                config.expect("monitored execution preflight"),
                permit,
                true,
            )
            .await?;
            if !matches!(outcome, super::create::LaunchOutcome::Started) {
                return Ok(RpcReply::error(
                    409,
                    "execution changed while the session operation was admitted",
                ));
            }
        }
    }
    let reply = result?;
    Ok(reply)
}

fn requires_admission(method: &str, tail: &str) -> bool {
    if method != "POST" {
        return false;
    }
    let path = tail_path(tail);
    matches!(path, "fork" | "prompt" | "compact" | "handoff")
        || path
            .strip_prefix("subagents/")
            .is_some_and(|rest| rest.ends_with("/steer"))
}

/// Delete a single top-level session on the owning node:
/// - refuses actively running/pending/cancelling executions (409) so no live
///   worker task can write back and resurrect the deleted session;
/// - deletes the local session store row (tolerating 404 when the execution
///   was interrupted before session store initialization or already removed);
/// - forgets the worker journal record so future full index reports never
///   resurrect the deleted session in the control plane.
async fn delete_session(
    worker: &Worker,
    id: &str,
    scope: Option<std::path::PathBuf>,
) -> Result<RpcReply> {
    let gate = worker.lifecycle_gate(id).await;
    let _guard = gate.lock().await;
    let current = worker.inner.journal.lock().await.get(id).await?;
    let active = worker.inner.active.lock().await.contains_key(id);
    if active
        || current.as_ref().is_some_and(|record| {
            matches!(
                record.assignment.index.status,
                ExecutionStatus::Pending
                    | ExecutionStatus::Running
                    | ExecutionStatus::Cancelling
            )
        })
    {
        return Ok(RpcReply::error(
            409,
            "session is still running; interrupt it before deleting",
        ));
    }
    let path = format!("/api/sessions/{id}");
    let reply = opencoder_core::agent::scope::with_root(
        scope,
        native(worker, "DELETE", &path, Value::Null),
    )
    .await?;
    if reply.status >= 300 && !(reply.status == 404 && current.is_some()) {
        return Ok(reply);
    }
    if reply.status == 404 {
        opencoder_session::mcp::cleanup(id).await;
    }
    #[cfg(target_os = "linux")]
    if let Some(record) = current
        .as_ref()
        .filter(|record| record.assignment.index.kind == ExecutionKind::Operator)
    {
        if let Err(error) =
            super::operator_env::release_identity_for_record(&worker.inner.layout, record)
        {
            tracing::warn!(%id, %error, "operator identity release failed during session delete");
        }
    }
    worker.inner.journal.lock().await.forget(id)?;
    opencoder_session::loop_registry::notify_change();
    Ok(RpcReply::ok(json!({"ok": true, "id": id})))
}

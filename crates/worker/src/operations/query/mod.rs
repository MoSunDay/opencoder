mod chunks;
mod dag_context;
pub(super) mod dag_step_events;
mod dag_steps;
mod inspect;
mod pages;
pub(in crate::operations) mod project;
pub(super) mod session;
#[cfg(test)]
mod tests;
mod view;

use crate::Worker;
use anyhow::Result;
use axum::{body::Body, http::Request};
use opencoder_core::fleet::*;
use serde_json::{json, Value};
use tower::ServiceExt;

pub(super) use chunks::{detail_field, event_payload};
pub(super) use dag_step_events::dag_step_events;
pub(super) use dag_steps::dag_steps;
pub(super) use inspect::inspect;
pub(super) use pages::{messages, project_runs, team_turns, todo_items};

/// Reserve envelope headroom so the outer `NodeFrame::Reply` wrapper stays
/// within [`MAX_REPLY_BYTES`].
const REPLY_ENVELOPE_RESERVE: usize = 4096;

pub(crate) async fn read_reply(response: axum::response::Response) -> Result<RpcReply> {
    let status = response.status().as_u16();
    let limit = MAX_REPLY_BYTES.saturating_sub(REPLY_ENVELOPE_RESERVE);
    let bytes = match axum::body::to_bytes(response.into_body(), limit).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return Ok(RpcReply::error(
                413,
                "response exceeds node reply frame limit",
            ));
        }
    };
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"error":String::from_utf8_lossy(&bytes)}))
    };
    Ok(RpcReply { status, body })
}

/// Choose how many leading event frames fit in one poll page.
/// Normal multi-event pages stay within `MAX_FRAME_BYTES - 2048` (~2 MiB) so
/// SSE polling stays lightweight, while a single large event (such as a
/// `view_image` `ToolEnd` carrying a <=4 MiB base64 image) is still delivered
/// solo up to `MAX_REPLY_BYTES - REPLY_ENVELOPE_RESERVE` instead of stalling
/// the stream permanently with 413.
pub(super) fn pack_event_frames(frames: &[Value]) -> Result<usize> {
    let page_budget = MAX_FRAME_BYTES.saturating_sub(2048);
    let single_budget = MAX_REPLY_BYTES.saturating_sub(REPLY_ENVELOPE_RESERVE);
    let mut bytes = 0usize;
    let mut count = 0usize;
    for frame in frames {
        let size = serde_json::to_vec(frame)?.len();
        if count == 0 && size > page_budget {
            return Ok(usize::from(size <= single_budget));
        }
        if count == 200 || bytes + size > page_budget {
            break;
        }
        bytes += size;
        count += 1;
    }
    Ok(count)
}
pub(crate) async fn native(
    worker: &Worker,
    method: &str,
    path: &str,
    body: Value,
) -> Result<RpcReply> {
    let text = if body.is_null() {
        String::new()
    } else {
        serde_json::to_string(&body)?
    };
    let (state, config) = crate::brain::workdir::native_state(worker, path).await?;
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(text))?;
    if let Some(config) = config {
        request.extensions_mut().insert(config);
    }
    read_reply(
        opencoder_web::build_app(state, None, false)
            .oneshot(request)
            .await?,
    )
    .await
}
pub(super) async fn accepted_request(
    worker: &Worker,
    execution: &ExecutionRef,
) -> Result<RpcReply> {
    if !valid_id(&execution.id) {
        return Ok(RpcReply::error(400, "invalid execution id"));
    }
    let record = worker
        .read_record(&execution.id)
        .await?
        .map(std::sync::Arc::unwrap_or_clone);
    let Some(record) = record else {
        return Ok(RpcReply::error(404, "accepted request not found"));
    };
    if record.assignment.request.kind != execution.kind
        || record.assignment.index.kind != execution.kind
    {
        return Ok(RpcReply::error(409, "execution kind mismatch"));
    }
    let body = json!({
        "id": record.assignment.request.id,
        "kind": record.assignment.request.kind,
        "receipt": record.assignment.request.input.get("brain_receipt"),
    });
    if serde_json::to_vec(&body)?.len() > MAX_FRAME_BYTES - 2048 {
        return Ok(RpcReply::error(
            413,
            "accepted request receipt is too large",
        ));
    }
    Ok(RpcReply::ok(body))
}

pub(super) async fn events(
    worker: &Worker,
    execution: &ExecutionRef,
    after: i64,
) -> Result<RpcReply> {
    if let Some(reply) = super::validate_reference(worker, execution).await? {
        return Ok(reply);
    }
    if execution.kind == ExecutionKind::Project && execution.id.starts_with("prun-") {
        return project::events(worker, &execution.id, after).await;
    }
    let id = execution.id.as_str();
    let run = worker
        .inner
        .state
        .project
        .require()?
        .projects
        .get_todo_run_summary(id)
        .await?;
    let id = run
        .as_ref()
        .and_then(|r| r.session_id.as_deref())
        .unwrap_or(id);
    let record = worker
        .read_record(id)
        .await?
        .map(std::sync::Arc::unwrap_or_clone);
    let is_session = record.as_ref().is_none_or(|r| {
        matches!(
            r.assignment.request.kind,
            ExecutionKind::Agent
                | ExecutionKind::Maintenance
                | ExecutionKind::Operator
                | ExecutionKind::Dag
        )
    });
    let mut source_more = false;
    let mut head_seq = None;
    let mut finished_override = None;
    let mut frames: Vec<Value> = if is_session {
        if worker.inner.state.store.get_session(id).await?.is_none() {
            return Ok(match record {
                Some(record) => {
                    // A session execution is accepted before its workload
                    // task creates the local session row. Keep the event
                    // stream open while that pending/running task is being
                    // scheduled; reporting `finished: true` here makes the
                    // control-plane SSE close before the Agent's first
                    // prompt can produce any frames.
                    let active = worker.inner.active.lock().await.contains_key(id);
                    let pending = record.assignment.index.status == ExecutionStatus::Pending;
                    RpcReply::ok(json!({"events":[],"more":false,"head_seq":0,
                        "finished":!active && !pending}))
                }
                None => RpcReply::error(404, "session not found"),
            });
        }
        // Capture the replay watermark before reading a bounded page. A DAG can
        // have an execution ID without the session ID prefix used by legacy APIs.
        head_seq = Some(worker.inner.state.store.last_event_seq(id).await?);
        let page = match worker
            .inner
            .state
            .store
            .events_page(id, after, EVENT_PAGE_MAX, QUERY_RESPONSE_BYTES - 64 * 1024)
            .await
        {
            Ok(page) => page,
            Err(error)
                if error
                    .to_string()
                    .contains("exceeds the event page byte limit") =>
            {
                return Ok(RpcReply::error(413, error.to_string()));
            }
            Err(error) => return Err(error),
        };
        source_more = page.more;
        page.events.into_iter().map(|e| json!({"seq":e.seq,"kind":e.sse_kind.unwrap_or_else(|| "status".into()),"data":e.payload,"ts":e.ts})).collect()
    } else if record.as_ref().is_some_and(|r| {
        matches!(
            r.assignment.request.kind,
            ExecutionKind::Todos | ExecutionKind::Brain
        )
    }) {
        if record.as_ref().is_some_and(|r| {
            r.assignment.request.kind == ExecutionKind::Brain
                && matches!(
                    r.assignment.request.input["schema_version"].as_u64(),
                    Some(4..=7)
                )
        }) {
            let snapshot = worker.inner.state.store.brain_layered(id).await?;
            finished_override = snapshot
                .as_ref()
                .map(|snapshot| snapshot.run.phase.terminal());
            let page = worker
                .inner
                .state
                .store
                .brain_layered_events(id, after.max(0) as u64, EVENT_PAGE_MAX)
                .await?;
            source_more = page.len() == EVENT_PAGE_MAX as usize;
            let frames: Vec<Value> = page
                .into_iter()
                .map(|event| {
                    json!({
                        "seq": event.seq,
                        "kind": event.event_type,
                        "data": event,
                        "ts": event.at_ms,
                    })
                })
                .collect();
            head_seq = frames.last().and_then(|frame| frame["seq"].as_i64());
            frames
        } else {
            let page = match worker
                .inner
                .state
                .store
                .todo_events_page(id, after, EVENT_PAGE_MAX, QUERY_RESPONSE_BYTES - 64 * 1024)
                .await
            {
                Ok(page) => page,
                Err(error)
                    if error
                        .to_string()
                        .contains("exceeds the event page byte limit") =>
                {
                    return Ok(RpcReply::error(413, error.to_string()));
                }
                Err(error) => return Err(error),
            };
            source_more = page.more;
            page.events
                .into_iter()
                .map(|e| json!({"seq":e.seq,"kind":e.kind,"data":e.payload,"ts":e.ts}))
                .collect()
        }
    } else {
        record
            .as_ref()
            .unwrap()
            .events
            .iter()
            .filter(|e| e.seq.is_some_and(|seq| seq > after))
            .map(|e| json!(e))
            .collect()
    };
    let count = pack_event_frames(&frames)?;
    if count == 0 && !frames.is_empty() {
        return Ok(RpcReply::error(
            413,
            "event exceeds the control frame limit",
        ));
    }
    let more = source_more || frames.len() > count;
    frames.truncate(count);
    let draining = worker
        .inner
        .state
        .handles
        .lock()
        .await
        .get(id)
        .is_some_and(|h| h.draining.load(std::sync::atomic::Ordering::SeqCst));
    // A continuation can have a saved transcript while it waits for a host
    // slot. No active drain exists yet, but its accepted input is unfinished.
    let queued_session = record.as_ref().is_some_and(|r| {
        matches!(
            r.assignment.index.kind,
            ExecutionKind::Agent | ExecutionKind::Operator | ExecutionKind::Maintenance
        ) && r.assignment.index.status == ExecutionStatus::Pending
    });
    let finished = finished_override.unwrap_or(
        !draining && !queued_session && !worker.inner.active.lock().await.contains_key(id),
    );
    let mut body = json!({"events":frames,"more":more,"finished":finished});
    if let Some(seq) = head_seq {
        body["head_seq"] = json!(seq);
    }
    Ok(RpcReply::ok(body))
}

pub(super) mod instances;

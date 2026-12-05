//! Pending-input inspection/management (TUI queue-panel parity over HTTP):
//! list what is queued/steered but not yet consumed, delete one, swap order.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use opencoder_store::Delivery;

use crate::AppState;
use crate::api::{error_400, error_500};

#[derive(Deserialize, Default)]
pub struct InputsQuery {
    pub delivery: Option<String>,
}

/// GET /api/sessions/:id/inputs?delivery=queue|steer (default steer).
///
/// Lists still-pending (unpromoted) inputs of that delivery. A missing
/// session row is not an error — an empty list is fine.
pub async fn list_inputs(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<InputsQuery>,
) -> Response {
    let delivery = match q.delivery.as_deref() {
        None => Delivery::Steer,
        Some(s) => match Delivery::parse(s) {
            Some(d) => d,
            None => {
                return error_400(format!(
                    "invalid delivery {s:?}: expected \"steer\" or \"queue\""
                ));
            }
        },
    };
    let rows = match state.store.pending_inputs(&id, delivery).await {
        Ok(v) => v,
        Err(e) => return error_500(format!("pending_inputs: {e:#}")),
    };
    let inputs: Vec<_> = rows
        .iter()
        .map(|i| {
            json!({
                "seq": i.seq,
                "delivery": i.delivery.as_str(),
                "prompt": i.prompt,
                "admitted_seq": i.admitted_seq,
                "promoted_seq": i.promoted_seq,
                "images": i.images.len(),
            })
        })
        .collect();
    Json(json!({ "inputs": inputs })).into_response()
}

/// DELETE /api/sessions/:id/inputs/:seq — remove a pending input before the
/// drain consumes it (mirrors the TUI queue panel). 404 when the seq is not
/// currently pending in EITHER delivery (already consumed / wrong session).
pub async fn delete_input(
    State(state): State<Arc<AppState>>,
    Path((id, seq)): Path<(String, i64)>,
) -> Response {
    if let Some(resp) = crate::api::reject_node_session(&state, &id).await {
        return resp;
    }
    let store = state.store.clone();
    let is_pending =
        |rows: &Vec<opencoder_store::SessionInput>| rows.iter().any(|i| i.seq == Some(seq));
    let (steer, queue) = match (
        store.pending_inputs(&id, Delivery::Steer).await,
        store.pending_inputs(&id, Delivery::Queue).await,
    ) {
        (Ok(a), Ok(b)) => (is_pending(&a), is_pending(&b)),
        (Err(e), _) | (_, Err(e)) => return error_500(format!("pending_inputs: {e:#}")),
    };
    if !steer && !queue {
        return (
            axum::http::StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": format!("input {seq} not pending") })),
        )
            .into_response();
    }
    match store.delete_input(seq).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => error_500(format!("delete_input: {e:#}")),
    }
}

/// POST /api/sessions/:id/steer — the queue panel's `>` button: absorb the
/// already-pending steer NOW instead of waiting for the next boundary (TUI
/// `>` SteerSubmit parity; session-scoped, not per-input). Pure decisions:
/// - draining + pending steer: `fire_turn_cancel` so the parent's current
///   turn ends and the steer is absorbed at the boundary (never a hard
///   abort), plus `fire_child_cancels` when children are live (TUI
///   CancelChildrenAndSteer / SteerParent);
/// - draining + children but no pending steer: children only
///   (CancelChildren) — a queued child result unblocks the parent loop;
/// - idle + any pending row: start an empty-prompt drain that consumes one
///   pending input immediately (StartTurn); a hard interrupt is not
///   resurrected, the drain simply runs its round boundaries;
/// - otherwise: noop — NO token is fired, no drain spawned.
pub async fn post_steer_now(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    runtime_config: Option<axum::Extension<opencoder_core::Config>>,
) -> Response {
    if let Some(resp) = crate::api::reject_node_session(&state, &id).await {
        return resp;
    }
    let (handle, _lifecycle) =
        crate::handle_lifecycle::lock_session_lifecycle(&state.handles, &id).await;
    if handle.draining.load(std::sync::atomic::Ordering::SeqCst) {
        let has_steer = has_pending(&state, &id, Delivery::Steer).await;
        // `fire_child_cancels` is a no-op on an empty registry, so calling it
        // unconditionally fires nothing when no child is live.
        let children_fired = opencoder_session::fire_child_cancels(&handle.child_cancels);
        if has_steer {
            opencoder_session::fire_turn_cancel(&handle.turn_cancel);
        }
        let action = match (has_steer, children_fired) {
            (true, true) => "cancelled_children_and_steered",
            (true, false) => "steered",
            (false, true) => "cancelled_children",
            (false, false) => "noop",
        };
        return Json(json!({ "ok": true, "action": action })).into_response();
    }
    let pending = has_pending(&state, &id, Delivery::Steer).await
        || has_pending(&state, &id, Delivery::Queue).await;
    if !pending {
        return Json(json!({ "ok": true, "action": "noop" })).into_response();
    }
    let config = match crate::api_ops::load_config(&state, runtime_config) {
        Ok(c) => c,
        Err(r) => return *r,
    };
    let client = match crate::api_ops::build_client(&state, &config) {
        Ok(c) => c,
        Err(r) => return *r,
    };
    crate::handle::start_drain_locked(
        state.handles.clone(),
        state.store.clone(),
        &id,
        client,
        state.workdir.clone(),
        state.config_home.clone(),
        config,
        &handle,
    )
    .await;
    Json(json!({ "ok": true, "action": "started" })).into_response()
}

#[derive(Deserialize)]
pub struct ReorderBody {
    pub a: i64,
    pub b: i64,
}

/// POST /api/sessions/:id/inputs/reorder — swap the drain order of two
/// pending inputs by exchanging their `admitted_seq` (TUI queue-panel parity).
pub async fn reorder_inputs(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<ReorderBody>,
) -> Response {
    if let Some(resp) = crate::api::reject_node_session(&state, &id).await {
        return resp;
    }
    match state.store.swap_input_order(&id, body.a, body.b).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => error_500(format!("swap_input_order: {e:#}")),
    }
}

/// True when at least one unpromoted input of `delivery` is still pending.
async fn has_pending(state: &AppState, id: &str, delivery: Delivery) -> bool {
    matches!(
        state.store.pending_inputs(id, delivery).await,
        Ok(rows) if !rows.is_empty()
    )
}

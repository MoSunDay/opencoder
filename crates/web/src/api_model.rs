//! `POST /api/sessions/:id/model` — session model switching.
//!
//! Idle picks keep the original contract: persist to the session meta,
//! broadcast a durable `model_switched`, flip `handle.overrides.model`.
//! While a drain runs, the pick is ENQUEUED on the handle's stable
//! `ModelSwitchQueue` (TUI `/model` parity): the runner applies it at its
//! next round boundary — persisting the mode override itself and emitting
//! `ModelSwitch` (durable) plus `ModelOverrideApplied` (live-only) — and
//! `handle/drain.rs` writes the applied SHARED model back into
//! `handle.overrides.model` so the next drain builds the same base; Act/Plan
//! picks persist in their own metadata slots and every resume re-derives
//! them.
//! The web side never writes the store at enqueue time: the runner's
//! `apply_model_pick` owns that persistence. `persist_default` stays
//! idle-only: a global default flip mid-run would race the runner's own
//! turn-boundary config reload ("Provider changes apply when idle" in the
//! TUI).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::Json;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use opencoder_core::ConfigMode;
use opencoder_session::{drain_round_boundaries, queue_model_switch};
use serde::Deserialize;
use serde_json::json;
use tracing::warn;

use opencoder_store::SessionPatch;

use crate::AppState;
use crate::api::{error_409, error_500, reject_node_session};

/// Request body for `POST /sessions/:id/model`.
///
/// `persist_default = true` additionally writes the model as the global
/// default in `opencoder.json` via `Config::save` (defaults to false, i.e.
/// session-only — matching the TUI's default).
#[derive(Deserialize)]
pub struct ModelBody {
    pub value: String,
    #[serde(default)]
    pub persist_default: bool,
}

/// Session agent → config mode for a queued pick. `model.rs`
/// `config_mode_for_agent` reduced to the two built-in primary heads; every
/// other name (custom cards, command role, workflow) owns no mode view and
/// rides the Shared base.
pub fn mode_for_session_agent(agent: Option<&str>) -> ConfigMode {
    match agent {
        Some("act") => ConfigMode::Act,
        Some("plan") => ConfigMode::Plan,
        _ => ConfigMode::Shared,
    }
}

pub async fn post_model(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<ModelBody>,
) -> Response {
    if let Some(resp) = reject_node_session(&state, &id).await {
        return resp;
    }
    // get-or-create the handle so the override is never dropped, even right
    // after create_session when no drain has started yet.
    let (handle, _lifecycle) =
        crate::handle_lifecycle::lock_session_lifecycle(&state.handles, &id).await;
    // Codex owns its model in BOTH paths — checked before the drain gate so a
    // running Codex session refuses instead of enqueueing a doomed pick.
    if let Some(response) = crate::api_ops::reject_codex_override(&state, &id).await {
        return response;
    }
    if handle.draining.load(Ordering::SeqCst) {
        if body.persist_default {
            return error_409("persist_default applies when idle");
        }
        // The agent the RUNNING drain resolved (`resume` prefers the stored
        // session agent), falling back to the session meta while the drain is
        // still spinning up. A stale runtime override must not choose the
        // slot: it outlives the agent that set it, so a pick derived from it
        // landed in the wrong mode view.
        let agent = match handle
            .active_agent
            .lock()
            .ok()
            .and_then(|active| active.clone())
        {
            Some(a) => Some(a),
            None => state
                .store
                .get_session(&id)
                .await
                .ok()
                .flatten()
                .and_then(|m| m.agent),
        };
        queue_model_switch(
            &handle.model_switch_queue,
            mode_for_session_agent(agent.as_deref()),
            body.value.clone(),
        );
        return Json(json!({ "ok": true, "model": body.value, "queued": true })).into_response();
    }
    // An explicit idle choice wins: drop picks queued by a drain that already
    // ended between its last round boundary and now, so the next drain's
    // first boundary cannot override what the user just selected.
    drop(drain_round_boundaries(&handle.model_switch_queue));
    // Keep the old value only for a global-config save failure rollback.
    let old_model = match state.store.get_session(&id).await {
        Ok(m) => m,
        Err(e) => {
            warn!(error = %e, session_id = %id, "post_model: get_session for rollback failed");
            None
        }
    };
    if let Err(e) = state
        .store
        .update_session(
            &id,
            &SessionPatch {
                model: Some(body.value.clone()),
                updated_at: Some(opencoder_core::message::now_ms()),
                ..Default::default()
            },
        )
        .await
    {
        return error_500(format!("update_session: {e:#}"));
    }
    // A refused request never mutates the global default. Save failure rolls
    // back the session meta while the lifecycle lock still excludes a drain.
    if body.persist_default {
        let patch = serde_json::json!({ "model": &body.value });
        if let Err(e) = opencoder_core::Config::save(&state.workdir, &patch) {
            let rollback = SessionPatch::rollback_model(old_model.as_ref());
            let _ = state.store.update_session(&id, &rollback).await;
            return error_500(format!("persist_default failed: {e:#}"));
        }
    }
    handle.overrides.lock().await.model = Some(body.value.clone());
    // TUI parity: same broadcast+persist contract as POST /agent above.
    crate::handle::broadcast_persist_event(
        &state.store,
        &handle,
        &id,
        opencoder_session::SessionEvent::ModelSwitch(body.value.clone()),
    )
    .await;
    Json(json!({ "ok": true, "model": body.value })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two built-in primary heads map to their own config modes; every
    /// other (or missing) agent rides the Shared base.
    #[test]
    fn mode_for_session_agent_maps_primary_heads_and_defaults_to_shared() {
        assert_eq!(mode_for_session_agent(Some("act")), ConfigMode::Act);
        assert_eq!(mode_for_session_agent(Some("plan")), ConfigMode::Plan);
        assert_eq!(mode_for_session_agent(Some("explore")), ConfigMode::Shared);
        assert_eq!(mode_for_session_agent(Some("command")), ConfigMode::Shared);
        assert_eq!(mode_for_session_agent(None), ConfigMode::Shared);
    }
}

//! Metadata endpoints for the web UI: requirement annotation, provider/model
//! catalog, skill catalog.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use opencoder_core::{Config, ConfigMode};
use opencoder_store::{SessionMeta, SessionPatch};

use crate::api::error_500;
use crate::cmd::DrainCmd;
use crate::handle::send_cmd;
use crate::AppState;

#[derive(Deserialize, Default)]
pub struct AnnotationBody {
    #[serde(default)]
    pub text: Option<String>,
}

/// POST /api/sessions/:id/annotation — set or clear the requirement
/// annotation (TUI `/requirement` parity). Absent body / `null` / blank text
/// all mean CLEAR. Persists first, then forwards to a live drain via
/// `DrainCmd::SetAnnotation` so the in-memory session agrees with the store.
/// Returns the effective state read back from the store.
pub async fn post_annotation(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Option<Json<AnnotationBody>>,
) -> Response {
    let text = body.and_then(|Json(b)| b.text);
    let effective = text.filter(|t| !t.trim().is_empty());
    if store_missing(&state, &id).await {
        return not_found(&id);
    }
    let patch = match &effective {
        None => SessionPatch {
            clear_requirement: true,
            updated_at: Some(opencoder_core::message::now_ms()),
            ..Default::default()
        },
        Some(t) => SessionPatch {
            requirement: Some(t.clone()),
            updated_at: Some(opencoder_core::message::now_ms()),
            ..Default::default()
        },
    };
    if let Err(e) = state.store.update_session(&id, &patch).await {
        return error_500(format!("update_session: {e:#}"));
    }
    // Live-drain parity: same clear semantics as the store write.
    if live_and_draining(&state, &id).await {
        send_cmd(
            &state.handles,
            &id,
            DrainCmd::SetAnnotation(effective.clone()),
        )
        .await;
    }
    let requirement = state
        .store
        .get_session(&id)
        .await
        .ok()
        .flatten()
        .and_then(|m| m.requirement);
    Json(json!({ "ok": true, "requirement": requirement })).into_response()
}
/// GET /api/models — provider/model catalog for a dropdown of
/// "provider/model" ids. Sanitized by construction: api_key and header
/// VALUES are never serialized — only provider name, model id, base_url.
pub async fn get_models(State(state): State<Arc<AppState>>) -> Response {
    let config = match Config::load_with_home(&state.workdir, state.config_home.as_deref()) {
        Ok(c) => c,
        Err(e) => return error_500(format!("config: {e:#}")),
    };
    let mut providers = vec![json!({
        "provider": "(default)",
        "model": config.model,
        "base_url": config.provider.base_url,
    })];
    for name in sorted_provider_names(&config) {
        let cfg = &config.providers[&name];
        providers.push(json!({
            "provider": name,
            "model": cfg.model,
            "base_url": cfg.base_url,
        }));
    }
    // Flat dropdown entries: the default full id, then "name/model" for every
    // named provider that carries a default model. Deduplicated preserving
    // first-seen order — the default provider's id can equal a named
    // provider's "name/model" (e.g. default "a/b" + provider "a" model "b"),
    // and a dropdown must not list it twice.
    let mut models = vec![config.model.clone()];
    for name in sorted_provider_names(&config) {
        if let Some(m) = config.providers[&name].model.clone() {
            let id = format!("{name}/{m}");
            if !models.contains(&id) {
                models.push(id);
            }
        }
    }
    let shared_limit = config
        .effective_for_mode(ConfigMode::Shared)
        .context_limit();
    let act_limit = config.effective_for_mode(ConfigMode::Act).context_limit();
    let plan_limit = config.effective_for_mode(ConfigMode::Plan).context_limit();
    Json(json!({
        "default": config.model,
        "context_limit": shared_limit,
        "compaction_threshold": config.compaction.context_threshold,
        "mode_context_limits": {
            "shared": shared_limit,
            "act": act_limit,
            "plan": plan_limit,
        },
        "providers": providers,
        "models": models,
    }))
    .into_response()
}

/// Resolve `(context_limit, compaction_threshold)` matching TUI
/// `model_scope::effective_for_mode` + `config.compaction.context_threshold`.
pub(crate) fn context_budget_for_config(
    config: &Config,
    agent: Option<&str>,
    has_overrides: bool,
) -> (u64, u64) {
    let mode = match agent {
        Some("act") => ConfigMode::Act,
        Some("plan") => ConfigMode::Plan,
        _ => ConfigMode::Shared,
    };
    let effective = match (mode, has_overrides) {
        (ConfigMode::Act | ConfigMode::Plan, false) => config.clone(),
        _ => config.effective_for_mode(mode),
    };
    (
        effective.context_limit(),
        config.compaction.context_threshold,
    )
}

/// Resolve a session's effective context budget and inject `context_limit`
/// and `compaction_threshold` into its serialized `meta` JSON object (when
/// present). Mirrors TUI `app_bootstrap` / `model_scope` budget resolution.
pub(crate) async fn session_meta_with_budget(
    state: &AppState,
    id: &str,
    meta: Option<&SessionMeta>,
) -> (serde_json::Value, u64, u64) {
    let has_overrides = state
        .store
        .get_session_model_overrides(id)
        .await
        .ok()
        .flatten()
        .is_some();
    let config =
        Config::load_with_home(&state.workdir, state.config_home.as_deref()).unwrap_or_default();
    let (context_limit, compaction_threshold) = context_budget_for_config(
        &config,
        meta.and_then(|m| m.agent.as_deref()),
        has_overrides,
    );
    let mut meta_json = serde_json::to_value(meta).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = meta_json.as_object_mut() {
        obj.insert("context_limit".into(), json!(context_limit));
        obj.insert("compaction_threshold".into(), json!(compaction_threshold));
    }
    (meta_json, context_limit, compaction_threshold)
}

/// GET /api/skills — discovered skills with their enabled flag. Body text is
/// deliberately omitted: the frontend only needs name + description.
pub async fn get_skills(State(state): State<Arc<AppState>>) -> Response {
    let config = match Config::load_with_home(&state.workdir, state.config_home.as_deref()) {
        Ok(c) => c,
        Err(e) => return error_500(format!("config: {e:#}")),
    };
    let skills: Vec<_> = opencoder_core::skill::discover()
        .into_iter()
        .map(|s| {
            json!({
                "name": s.name,
                "description": s.description,
                "enabled": config.skills.get(&s.name).map(|c| c.enabled).unwrap_or(false),
            })
        })
        .collect();
    Json(json!({ "skills": skills })).into_response()
}

fn sorted_provider_names(config: &Config) -> Vec<String> {
    let mut names: Vec<_> = config.providers.keys().cloned().collect();
    names.sort();
    names
}

async fn store_missing(state: &AppState, id: &str) -> bool {
    matches!(state.store.get_session(id).await, Ok(None))
}

/// Whether a live handle exists AND a drain is currently running — only then
/// is forwarding a drain command meaningful (otherwise the next resume reads
/// the persisted state we just wrote).
async fn live_and_draining(state: &AppState, id: &str) -> bool {
    let map = state.handles.lock().await;
    map.get(id)
        .is_some_and(|h| h.draining.load(Ordering::SeqCst))
}

fn not_found(id: &str) -> Response {
    (
        axum::http::StatusCode::NOT_FOUND,
        Json(json!({ "ok": false, "error": format!("session not found: {id}") })),
    )
        .into_response()
}

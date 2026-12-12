//! Additional HTTP handlers for feature-parity with the TUI:
//! fork, compact, handoff, config, skill, and background-process management.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use tracing::warn;

use opencoder_core::{Config, ConfigSaveRoute};
use opencoder_llm::{ChatClient, ChatStream};
use opencoder_store::SessionPatch;

use crate::api::{error_400, error_404, error_409, error_500};
use crate::cmd::DrainCmd;
use crate::handle::{send_cmd, start_drain_locked};
use crate::AppState;

pub(crate) async fn reject_codex_override(state: &AppState, id: &str) -> Option<Response> {
    match state.store.harness_runtime(id).await {
        Ok(Some(runtime)) if runtime.harness == opencoder_core::harness::Harness::Codex => {
            Some(error_409(
                "Codex owns its model, instructions and context; use a new session to change launch settings",
            ))
        }
        Ok(_) => None,
        Err(error) => Some(error_500(format!("harness state: {error:#}"))),
    }
}

// ── fork ──────────────────────────────────────────────────────────────────

/// POST /api/sessions/:id/fork — clone a session (meta + messages).
pub async fn fork_session(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    if let Some(resp) = crate::api::reject_node_session(&state, &id).await {
        return resp;
    }
    match state.store.get_session(&id).await {
        Ok(Some(_)) => {}
        Ok(None) => return error_404(format!("session not found: {id}")),
        Err(e) => return error_500(format!("get_session: {e:#}")),
    }
    match opencoder_session::fork::fork_session(state.store.as_ref(), &id).await {
        Ok(new_id) => Json(json!({ "id": new_id })).into_response(),
        Err(e) => error_500(format!("fork: {e:#}")),
    }
}

// ── compact ───────────────────────────────────────────────────────────────

/// POST /api/sessions/:id/compact — queue a manual compaction command.
pub async fn post_compact(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    runtime_config: Option<axum::Extension<Config>>,
) -> Response {
    if let Some(resp) = crate::api::reject_node_session(&state, &id).await {
        return resp;
    }
    if let Some(response) = reject_codex_override(&state, &id).await {
        return response;
    }
    match state.store.get_session(&id).await {
        Ok(Some(_)) => {}
        Ok(None) => return error_404(format!("session not found: {id}")),
        Err(e) => return error_500(format!("get_session: {e:#}")),
    }
    let config = match load_config(&state, runtime_config) {
        Ok(c) => c,
        Err(r) => return *r,
    };
    let client = match build_client(&state, &config) {
        Ok(c) => c,
        Err(r) => return *r,
    };
    // Queue the command FIRST (before spawning the drain) so it's in the
    // channel even if the drain processes instantly.
    let (handle, _lifecycle) =
        crate::handle_lifecycle::lock_session_lifecycle(&state.handles, &id).await;
    if let Err(e) = handle.cmd_tx.send(DrainCmd::Compact) {
        warn!(error = %e, session_id = %id, "post_compact: drain command not delivered");
    }
    start_drain_locked(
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
    Json(json!({ "ok": true })).into_response()
}

// ── handoff ───────────────────────────────────────────────────────────────

#[derive(Deserialize, Default)]
pub struct HandoffBody {
    #[serde(default)]
    pub extra: String,
}

/// POST /api/sessions/:id/handoff — execution handoff: collapse the transcript
/// to the newest assistant brief and switch to `act`.
pub async fn post_handoff(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    runtime_config: Option<axum::Extension<Config>>,
    body: Option<Json<HandoffBody>>,
) -> Response {
    if let Some(resp) = crate::api::reject_node_session(&state, &id).await {
        return resp;
    }
    if let Some(response) = reject_codex_override(&state, &id).await {
        return response;
    }
    match state.store.get_session(&id).await {
        Ok(Some(_)) => {}
        Ok(None) => return error_404(format!("session not found: {id}")),
        Err(e) => return error_500(format!("get_session: {e:#}")),
    }
    let extra = body.map(|b| b.extra.clone()).unwrap_or_default();
    let (handle, _lifecycle) =
        crate::handle_lifecycle::lock_session_lifecycle(&state.handles, &id).await;
    if handle.draining.load(Ordering::SeqCst) {
        return error_409("handoff refused while drain running");
    }
    let config = match load_config(&state, runtime_config) {
        Ok(c) => c,
        Err(r) => return *r,
    };
    let client = match build_client(&state, &config) {
        Ok(c) => c,
        Err(r) => return *r,
    };
    if let Err(e) = handle.cmd_tx.send(DrainCmd::Handoff { extra }) {
        return error_500(format!("post_handoff: drain command not delivered: {e}"));
    }
    start_drain_locked(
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
    Json(json!({ "ok": true })).into_response()
}

// ── config ────────────────────────────────────────────────────────────────

/// Apply a prompt-body `model` override to the drain config. A malformed
/// value ("" / "x" / "ab/c") returns the ready 400 naming it — never silently
/// applied, since it would resolve to a broken model id downstream. The 400
/// also fires before endpoint resolution, so it can't be masked by an
/// api-key failure. Wording mirrors the CLI `--model` rejection.
pub(crate) fn apply_prompt_model(config: &mut Config, model: Option<String>) -> Option<Response> {
    match model {
        Some(m) if !opencoder_core::config::is_suspicious_model(&m) => config.model = m,
        Some(m) => {
            return Some(error_400(format!(
                "invalid model `{m}`: malformed, expected \"provider/model\" with each side at least 2 chars"
            )));
        }
        None => {}
    }
    None
}

/// GET /api/config/envs — list local named configuration Envs and the active
/// Env selection for this workdir (names and origin only; no filesystem paths
/// or secret values leave the process).
pub async fn get_config_envs(State(state): State<Arc<AppState>>) -> Response {
    let envs = match opencoder_core::list_config_envs() {
        Ok(list) => list,
        Err(e) => return error_500(format!("list config envs: {e:#}")),
    };
    let status = match opencoder_core::config_env_status_for(&state.workdir) {
        Ok(status) => status,
        Err(e) => return error_500(format!("config env status: {e:#}")),
    };
    let source = match status.source {
        opencoder_core::ConfigEnvSource::Repo => "repo",
        opencoder_core::ConfigEnvSource::Global => "global",
        opencoder_core::ConfigEnvSource::None => "none",
    };
    let items: Vec<serde_json::Value> = envs
        .into_iter()
        .map(|item| {
            json!({
                "name": item.name,
                "active": status.active.as_deref() == Some(item.name.as_str()),
                "global_active": item.active,
            })
        })
        .collect();
    Json(json!({
        "envs": items,
        "active": status.active,
        "source": source,
        "repo_env": status.repo_env,
        "global_env": status.global_env,
        "stale_marker": status.stale_marker,
    }))
    .into_response()
}

/// GET /api/config — return the current on-disk config as JSON.
pub async fn get_config(State(state): State<Arc<AppState>>) -> Response {
    match Config::load_with_home(&state.workdir, state.config_home.as_deref()) {
        Ok(cfg) => {
            let val = serde_json::to_value(&cfg).unwrap_or_else(|_| json!({}));
            // Never echo provider secrets back: mask every `api_key` before
            // the response leaves the process.
            Json(opencoder_core::config::redact::redact_json(&val)).into_response()
        }
        Err(e) => error_500(format!("config load: {e:#}")),
    }
}

/// `?scope=` of `PATCH /api/config`: `repo` (default) merges the patch into
/// the repo config files only, `global` into the user-global `config.json`,
/// `env` into the Env selected for this workdir (the repo's `project.env`,
/// else the global active-Env marker; repo scope when none is active).
#[derive(serde::Deserialize, Default)]
pub struct ConfigScopeQuery {
    pub scope: Option<String>,
}

/// Map the `?scope=` value onto a core save route. An unknown value is an
/// error so a typo never silently writes to another scope.
pub fn config_save_route(scope: Option<&str>) -> Result<ConfigSaveRoute, String> {
    match scope {
        None | Some("repo") => Ok(ConfigSaveRoute::Auto),
        Some("global") => Ok(ConfigSaveRoute::Global),
        Some("env") => Ok(ConfigSaveRoute::EnvAware),
        Some(other) => Err(format!(
            "invalid scope `{other}`: expected repo, global or env"
        )),
    }
}

/// `true` when `route` would store the repo-scoped `project.env` key outside
/// the repo config files (the global file, or an Env that is active for this
/// workdir). Env routing falls back to repo scope when no Env is active, so
/// only a resolved active Env counts. An unresolvable selection (for example
/// a repo `project.env` naming a missing Env) is the error the save reports.
fn misroutes_repo_env(
    workdir: &std::path::Path,
    route: ConfigSaveRoute,
) -> opencoder_core::Result<bool> {
    match route {
        ConfigSaveRoute::Auto | ConfigSaveRoute::Project => Ok(false),
        ConfigSaveRoute::EnvAware | ConfigSaveRoute::ActiveEnv => {
            Ok(Config::save_target_for(workdir, route)?
                .active_env
                .is_some())
        }
        ConfigSaveRoute::Global => Ok(true),
    }
}

/// PATCH /api/config: merge a JSON patch into the config and reload.
///
/// `?scope=` selects the destination: `repo` (default) writes the project
/// config files and never the global ones, `global` writes the user-global
/// `config.json`, `env` writes the Env selected for this workdir (falling
/// back to repo scope when none is active). The repo-only key `project.env`
/// is refused with 400 for `global` and for an `env` save that resolves to
/// an active Env: it is only read from project files, so storing it elsewhere
/// would silently select nothing.
pub async fn patch_config(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ConfigScopeQuery>,
    Json(patch): Json<serde_json::Value>,
) -> Response {
    let route = match config_save_route(query.scope.as_deref()) {
        Ok(route) => route,
        Err(msg) => return error_400(msg),
    };
    if patch
        .get("project")
        .and_then(|project| project.get("env"))
        .is_some()
    {
        match misroutes_repo_env(&state.workdir, route) {
            Ok(true) => return error_400("project.env is repo-scoped: use scope=repo"),
            Ok(false) => {}
            Err(e) => return error_500(format!("config save: {e:#}")),
        }
    }
    // Pre-flight the core MCP name-collision guard (bug #14) so a bad
    // patch is a 4xx client error, not the save-time guard surfacing as a
    // 500. The probe mirrors the save's domain routing read-only; the
    // check-then-save window is accepted: the save re-checks before
    // writing and refuses the file, so a race cannot corrupt the config.
    // The probe reads the repo-routed domain files, so it only applies to
    // the repo and Env-aware routes; elsewhere the save-time guard stands.
    if matches!(route, ConfigSaveRoute::Auto | ConfigSaveRoute::EnvAware) {
        if let Some(msg) =
            opencoder_core::config::mcp_name_conflict_in_patch(&state.workdir, &patch)
        {
            return error_400(msg);
        }
    }
    if let Err(e) = Config::save_with_route(&state.workdir, &patch, route) {
        return error_500(format!("config save: {e:#}"));
    }
    // Reload all live sessions that have a handle.
    let session_ids: Vec<String> = {
        let map = state.handles.lock().await;
        map.keys().cloned().collect()
    };
    for sid in &session_ids {
        send_cmd(&state.handles, sid, DrainCmd::ReloadConfig).await;
    }
    Json(json!({ "ok": true })).into_response()
}

// ── skill ─────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct SkillBody {
    pub skill: Option<String>,
}

/// POST /api/sessions/:id/skill — set or clear the active skill.
pub async fn post_skill(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<SkillBody>,
) -> Response {
    if let Some(resp) = crate::api::reject_node_session(&state, &id).await {
        return resp;
    }
    match state.store.get_session(&id).await {
        Ok(Some(_)) => {}
        Ok(None) => return error_404(format!("session not found: {id}")),
        Err(e) => return error_500(format!("get_session: {e:#}")),
    }
    let mut patch = SessionPatch {
        updated_at: Some(opencoder_core::message::now_ms()),
        ..Default::default()
    };
    match &body.skill {
        Some(s) => patch.skill = Some(s.clone()),
        None => patch.clear_skill = true,
    }
    if let Err(e) = state.store.update_session(&id, &patch).await {
        return error_500(format!("update_session: {e:#}"));
    }
    send_cmd(&state.handles, &id, DrainCmd::SetSkill(body.skill.clone())).await;
    Json(json!({ "ok": true, "skill": body.skill })).into_response()
}

// ── background processes ──────────────────────────────────────────────────

/// GET /api/bg — list registered background processes (global).
pub async fn list_bg(State(_state): State<Arc<AppState>>) -> Response {
    let procs: Vec<serde_json::Value> = opencoder_session::tools::bg::list()
        .into_iter()
        .map(|info| {
            json!({
                "pid": info.pid,
                "output_path": info.output_path.to_string_lossy(),
            })
        })
        .collect();
    Json(json!({ "processes": procs })).into_response()
}

/// POST /api/bg/stop — kill all background processes.
pub async fn stop_bg(State(_state): State<Arc<AppState>>) -> Response {
    let killed = opencoder_session::tools::bg::kill_all();
    Json(json!({ "ok": true, "killed": killed })).into_response()
}

// ── helpers ───────────────────────────────────────────────────────────────

// Only the in-process execution adapter can install this extension. External
// HTTP clients continue loading normal workspace configuration.
pub(crate) fn load_config(
    state: &AppState,
    runtime_config: Option<axum::Extension<Config>>,
) -> Result<Config, Box<Response>> {
    runtime_config
        .map(|axum::Extension(config)| config)
        .map(Ok)
        .unwrap_or_else(|| Config::load_with_home(&state.workdir, state.config_home.as_deref()))
        .map_err(|e| Box::new(error_500(format!("config: {e:#}"))))
}

pub(crate) fn build_client(
    state: &AppState,
    config: &Config,
) -> Result<Arc<dyn ChatStream>, Box<Response>> {
    if let Some(c) = state.client_override.clone() {
        return Ok(c);
    }
    let ep = match config.resolve_endpoint() {
        Ok(v) => v,
        Err(e) => return Err(Box::new(error_500(format!("api_key: {e:#}")))),
    };
    match ChatClient::from_config(config, &ep) {
        Ok(c) => Ok(Arc::new(c) as Arc<dyn ChatStream>),
        Err(e) => Err(Box::new(error_500(format!("client: {e:#}")))),
    }
}

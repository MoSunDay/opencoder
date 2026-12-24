//! Session-scoped background shell observability and cancellation API.
//!
//! - `GET /api/sessions/:id/bg` lists background shells owned by session `:id`,
//!   merging durable `bg_shells` records with live in-memory handles so running
//!   status and output byte sizes stay current without exposing raw host paths.
//! - `GET /api/sessions/:id/bg/:bg_id/output?offset=&limit=` paginates bounded
//!   output lines via `opencoder_session::tools::bg_tool::read_output_page`
//!   after strict `(session_id, bg_id)` ownership verification.
//! - `POST /api/sessions/:id/bg/:bg_id/cancel` cancels ONE running background
//!   shell owned by `:id` (404 on missing/foreign id, 409 on non-running or
//!   stale handle; mirrors `post_subagent_cancel`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use opencoder_session::tools::bash::bg_launch::{BgShellSnapshot, BgShellStatus, StopOutcome};
use opencoder_session::tools::bg_tool::{read_output_page, DEFAULT_LIMIT};
use opencoder_store::{BgShellRecord, BgShellStatus as StoreBgShellStatus};

use crate::api::{error_404, error_409, error_500};
use crate::AppState;

#[derive(Deserialize, Default)]
pub struct OutputQuery {
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

struct MergedBgShell {
    bg_id: String,
    command: String,
    workdir: String,
    pid: u32,
    status: String,
    exit_code: Option<i32>,
    output_path: PathBuf,
    live_output_bytes: Option<u64>,
    started_at: i64,
    completed_at: Option<i64>,
    summary: Option<String>,
}

impl MergedBgShell {
    fn from_record(r: BgShellRecord) -> Self {
        Self {
            bg_id: r.bg_id,
            command: r.command,
            workdir: r.workdir,
            pid: r.pid,
            status: r.status.as_str().to_string(),
            exit_code: r.exit_code,
            output_path: PathBuf::from(r.output_path),
            live_output_bytes: None,
            started_at: r.started_at,
            completed_at: r.completed_at,
            summary: r.summary,
        }
    }

    fn from_snapshot(s: BgShellSnapshot) -> Self {
        Self {
            bg_id: s.bg_id,
            command: s.command,
            workdir: s.workdir.to_string_lossy().into_owned(),
            pid: s.pid,
            status: s.status.as_str().to_string(),
            exit_code: s.exit_code,
            output_path: s.output_path,
            live_output_bytes: Some(s.output_bytes),
            started_at: s.started_at_ms,
            completed_at: s.completed_at_ms,
            summary: None,
        }
    }

    fn overlay_live(&mut self, s: BgShellSnapshot) {
        self.pid = s.pid;
        self.status = s.status.as_str().to_string();
        if s.exit_code.is_some() {
            self.exit_code = s.exit_code;
        }
        if s.completed_at_ms.is_some() {
            self.completed_at = s.completed_at_ms;
        }
        self.live_output_bytes = Some(s.output_bytes);
        if !s.output_path.as_os_str().is_empty() {
            self.output_path = s.output_path;
        }
    }
}

fn to_shell_json(item: &MergedBgShell, output_bytes: u64) -> Value {
    json!({
        "id": item.bg_id,
        "bg_id": item.bg_id,
        "command": item.command,
        "workdir": item.workdir,
        "pid": item.pid,
        "status": item.status,
        "exit_code": item.exit_code,
        "output_bytes": output_bytes,
        "started_at": item.started_at,
        "completed_at": item.completed_at,
        "summary": item.summary,
    })
}

async fn ensure_session_exists(state: &AppState, id: &str) -> Option<Response> {
    match state.store.get_session(id).await {
        Ok(Some(_)) => None,
        Ok(None) => Some(error_404(format!("session not found: {id}"))),
        Err(e) => Some(error_500(format!("get_session: {e:#}"))),
    }
}

/// GET /api/sessions/:id/bg — session-scoped list of background shells.
pub async fn list_bg_shells(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    if let Some(resp) = ensure_session_exists(&state, &id).await {
        return resp;
    }
    let persisted = match state.store.list_bg_shells(&id).await {
        Ok(rows) => rows,
        Err(e) => return error_500(format!("list_bg_shells: {e:#}")),
    };
    let live = opencoder_session::list_live_bg_shells(&id);

    let mut by_id: HashMap<String, MergedBgShell> = HashMap::new();
    for rec in persisted {
        by_id.insert(rec.bg_id.clone(), MergedBgShell::from_record(rec));
    }
    for snap in live {
        match by_id.get_mut(&snap.bg_id) {
            Some(existing) => existing.overlay_live(snap),
            None => {
                by_id.insert(snap.bg_id.clone(), MergedBgShell::from_snapshot(snap));
            }
        }
    }

    let mut items: Vec<MergedBgShell> = by_id.into_values().collect();
    items.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| b.bg_id.cmp(&a.bg_id))
    });

    let paths_to_stat: Vec<Option<PathBuf>> = items
        .iter()
        .map(|it| {
            it.live_output_bytes
                .is_none()
                .then(|| it.output_path.clone())
        })
        .collect();
    let stat_sizes: Vec<u64> = tokio::task::spawn_blocking(move || {
        paths_to_stat
            .into_iter()
            .map(|opt| {
                opt.and_then(|p| std::fs::metadata(p).ok().map(|m| m.len()))
                    .unwrap_or(0)
            })
            .collect()
    })
    .await
    .unwrap_or_else(|_| vec![0; items.len()]);

    let shells: Vec<Value> = items
        .iter()
        .zip(stat_sizes)
        .map(|(it, disk_bytes)| to_shell_json(it, it.live_output_bytes.unwrap_or(disk_bytes)))
        .collect();
    Json(json!({ "shells": shells })).into_response()
}

/// GET /api/sessions/:id/bg/:bg_id/output?offset=&limit= — paginated log view.
pub async fn get_bg_shell_output(
    State(state): State<Arc<AppState>>,
    Path((id, bg_id)): Path<(String, String)>,
    Query(q): Query<OutputQuery>,
) -> Response {
    if let Some(resp) = ensure_session_exists(&state, &id).await {
        return resp;
    }

    let live = opencoder_session::get_live_bg_shell(&id, &bg_id);
    let record = match state.store.get_bg_shell_in_session(&id, &bg_id).await {
        Ok(r) => r,
        Err(e) => return error_500(format!("get_bg_shell: {e:#}")),
    };

    let (status, exit_code, output_path) = match (live, record) {
        (Some(s), _) => (s.status.as_str().to_string(), s.exit_code, s.output_path),
        (None, Some(r)) => (
            r.status.as_str().to_string(),
            r.exit_code,
            PathBuf::from(r.output_path),
        ),
        (None, None) => return error_404(format!("background shell not found: {bg_id}")),
    };

    let offset = q.offset.unwrap_or(1);
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT);
    let page =
        match tokio::task::spawn_blocking(move || read_output_page(&output_path, offset, limit))
            .await
        {
            Ok(Ok(page)) => page,
            Ok(Err(msg)) => return error_500(msg),
            Err(e) => return error_500(format!("read background output task failed: {e}")),
        };

    Json(json!({
        "id": bg_id,
        "bg_id": bg_id,
        "status": status,
        "exit_code": exit_code,
        "total_lines": page.total_lines,
        "offset": page.offset,
        "limit": page.limit,
        "content": page.content,
        "has_more": page.has_more,
    }))
    .into_response()
}

/// POST /api/sessions/:id/bg/:bg_id/cancel — cancel one running background shell.
pub async fn post_bg_shell_cancel(
    State(state): State<Arc<AppState>>,
    Path((id, bg_id)): Path<(String, String)>,
) -> Response {
    if let Some(resp) = crate::api::reject_node_session(&state, &id).await {
        return resp;
    }
    if let Some(resp) = ensure_session_exists(&state, &id).await {
        return resp;
    }

    let live = opencoder_session::get_live_bg_shell(&id, &bg_id);
    let record = match state.store.get_bg_shell_in_session(&id, &bg_id).await {
        Ok(r) => r,
        Err(e) => return error_500(format!("get_bg_shell: {e:#}")),
    };

    match (&live, &record) {
        (None, None) => return error_404(format!("background shell not found: {bg_id}")),
        (Some(s), _) if s.status != BgShellStatus::Running => {
            return error_409(format!(
                "background shell is not running: {}",
                s.status.as_str()
            ));
        }
        (None, Some(r)) if r.status != StoreBgShellStatus::Running => {
            return error_409(format!(
                "background shell is not running: {}",
                r.status.as_str()
            ));
        }
        (None, Some(_)) => return error_409("background shell is no longer running"),
        (Some(_), _) => {}
    }

    match opencoder_session::cancel_bg_shell(&id, &bg_id, Some(&state.store)).await {
        StopOutcome::Stopped => Json(json!({ "ok": true })).into_response(),
        StopOutcome::AlreadyFinished(st) => {
            error_409(format!("background shell is not running: {}", st.as_str()))
        }
        StopOutcome::NotFound => error_409("background shell is no longer running"),
    }
}

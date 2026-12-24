//! Minimal session-scoped background shell management tool (`bg`).
//!
//! One compact tool covering three operations (`list`, `read`, `stop`) so main
//! and `build` agents can inspect running/finished shells, paginate large output
//! via `line_window`, and stop daemons without bloating tool schema tokens.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use opencoder_core::message::now_ms;
use opencoder_core::{json, Tool, ToolContext, ToolOutput};
use opencoder_store::{BgShellRecord, BgShellStatus as StoreBgShellStatus, Store};
use serde_json::Value;

use super::bash::bg_launch::{
    get_for_session, list_for_session, BgShellSnapshot, BgShellStatus, StopOutcome,
};
use super::bg::STREAM_OUTPUT_LIMIT_BYTES;
use super::line_window::render_line_window;

/// Default and maximum line counts for `bg(action="read")`, matching `task_result`.
pub const DEFAULT_LIMIT: usize = 200;
pub const MAX_LIMIT: usize = 1000;
const CMD_PREVIEW_CHARS: usize = 80;
/// Cap raw file bytes read into memory when paginating a background shell log.
const MAX_READ_BYTES: u64 = (STREAM_OUTPUT_LIMIT_BYTES + 4096) as u64;

/// Paginated slice of a background shell output file, shared with TUI and Web API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgOutputPage {
    pub content: String,
    pub total_lines: usize,
    pub offset: usize,
    pub limit: usize,
    pub lines_read: usize,
    pub has_more: bool,
}

pub struct BgTool;

#[async_trait]
impl Tool for BgTool {
    fn name(&self) -> &str {
        "bg"
    }

    fn description(&self) -> &str {
        "Manage session background shells: list, read output, or stop."
    }

    fn parameters(&self) -> Value {
        let mut props = serde_json::Map::new();
        props.insert(
            "action".into(),
            serde_json::json!({
                "type": "string",
                "enum": ["list", "read", "stop"]
            }),
        );
        props.insert("id".into(), json::prop_str("Shell id (read/stop)."));
        props.insert(
            "offset".into(),
            serde_json::json!({ "type": "integer", "description": "1-based start line." }),
        );
        props.insert(
            "limit".into(),
            serde_json::json!({ "type": "integer", "description": "Max lines (default 200)." }),
        );
        json::object_schema(Value::Object(props), &["action"])
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        Ok(ToolOutput::err(
            "bg tool is handled by the runner and should not be called directly",
        ))
    }
}

/// Read a bounded output file and render the requested 1-based line window.
pub fn read_output_page(
    path: &Path,
    offset: usize,
    limit: usize,
) -> std::result::Result<BgOutputPage, String> {
    let offset = offset.max(1);
    let limit = limit.clamp(1, MAX_LIMIT);
    let raw = match File::open(path) {
        Ok(file) => {
            let mut buf = Vec::new();
            file.take(MAX_READ_BYTES)
                .read_to_end(&mut buf)
                .map_err(|e| format!("failed to read background output: {e}"))?;
            String::from_utf8_lossy(&buf).into_owned()
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("failed to open background output: {e}")),
    };
    let lines: Vec<&str> = raw.lines().collect();
    let (content, meta) = render_line_window(&lines, offset, limit);
    let has_more = meta.start + meta.lines_read < meta.total_lines || meta.token_capped;
    Ok(BgOutputPage {
        content,
        total_lines: meta.total_lines,
        offset,
        limit,
        lines_read: meta.lines_read,
        has_more,
    })
}

fn snapshot_from_record(rec: BgShellRecord) -> BgShellSnapshot {
    let status = match rec.status {
        StoreBgShellStatus::Running => BgShellStatus::Running,
        StoreBgShellStatus::Completed => BgShellStatus::Completed,
        StoreBgShellStatus::Failed => BgShellStatus::Failed,
        StoreBgShellStatus::Cancelled => BgShellStatus::Cancelled,
    };
    let output_path = PathBuf::from(rec.output_path);
    let output_bytes = std::fs::metadata(&output_path)
        .map(|m| m.len())
        .unwrap_or(0);
    BgShellSnapshot {
        bg_id: rec.bg_id,
        session_id: rec.session_id,
        command: rec.command,
        workdir: PathBuf::from(rec.workdir),
        pid: rec.pid,
        status,
        exit_code: rec.exit_code,
        output_path,
        output_bytes,
        started_at_ms: rec.started_at,
        completed_at_ms: rec.completed_at,
    }
}

/// Runner entry point: execute `bg` scoped strictly to `session_id`, falling
/// back to persisted store rows when a shell predates the current process.
pub(crate) async fn run(
    session_id: &str,
    store: Option<&Arc<dyn Store>>,
    input: &Value,
) -> ToolOutput {
    let action = match input.get("action").and_then(|v| v.as_str()) {
        Some(a) => a,
        None => return ToolOutput::err("bg: action must be \"list\", \"read\", or \"stop\""),
    };
    match action {
        "list" => run_list(session_id, store).await,
        "read" => run_read(session_id, store, input).await,
        "stop" => run_stop(session_id, store, input).await,
        _ => ToolOutput::err("bg: action must be \"list\", \"read\", or \"stop\""),
    }
}

async fn run_list(session_id: &str, store: Option<&Arc<dyn Store>>) -> ToolOutput {
    let live = list_for_session(session_id);
    let mut live_by_id: HashMap<String, BgShellSnapshot> =
        live.iter().cloned().map(|s| (s.bg_id.clone(), s)).collect();
    let mut merged: Vec<BgShellSnapshot> = Vec::new();
    if let Some(store) = store {
        if let Ok(records) = store.list_bg_shells(session_id).await {
            for rec in records {
                if let Some(snap) = live_by_id.remove(&rec.bg_id) {
                    merged.push(snap);
                } else {
                    merged.push(snapshot_from_record(rec));
                }
            }
        }
    }
    for snap in live {
        if live_by_id.remove(&snap.bg_id).is_some() {
            merged.push(snap);
        }
    }
    if merged.is_empty() {
        return ToolOutput::ok("no background shells");
    }
    let now = now_ms();
    let lines: Vec<String> = merged.iter().map(|s| format_list_row(s, now)).collect();
    ToolOutput::ok(lines.join("\n"))
}

fn format_list_row(snap: &BgShellSnapshot, now: i64) -> String {
    let end = snap.completed_at_ms.unwrap_or(now);
    let elapsed_secs = end.saturating_sub(snap.started_at_ms).max(0) / 1000;
    let exit_part = match snap.exit_code {
        Some(code) => format!("exit {code}"),
        None => "-".to_string(),
    };
    let preview = compact_command_preview(&snap.command, CMD_PREVIEW_CHARS);
    format!(
        "{} | {} | pid {} | {}s | {} | {}",
        snap.bg_id,
        snap.status.as_str(),
        snap.pid,
        elapsed_secs,
        exit_part,
        preview
    )
}

fn compact_command_preview(cmd: &str, max_chars: usize) -> String {
    let collapsed: String = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = collapsed.chars().count();
    if count <= max_chars {
        collapsed
    } else {
        let head: String = collapsed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        format!("{head}…")
    }
}

async fn run_read(session_id: &str, store: Option<&Arc<dyn Store>>, input: &Value) -> ToolOutput {
    let id = match input.get("id").and_then(|v| v.as_str()) {
        Some(id) if !id.is_empty() => id,
        _ => return ToolOutput::err("bg read requires an id"),
    };
    let snap = match get_for_session(session_id, id) {
        Some(snap) => snap,
        None => {
            let from_store = match store {
                Some(store) => store
                    .get_bg_shell_in_session(session_id, id)
                    .await
                    .ok()
                    .flatten()
                    .map(snapshot_from_record),
                None => None,
            };
            match from_store {
                Some(snap) => snap,
                None => {
                    return ToolOutput::err(format!("no background shell {id} in this session"))
                }
            }
        }
    };
    let offset = input
        .get("offset")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(1) as usize;
    let limit = match input.get("limit").and_then(|v| v.as_i64()) {
        Some(n) if n < 1 => return ToolOutput::err("bg read: limit must be at least 1"),
        Some(n) => (n as usize).min(MAX_LIMIT),
        None => DEFAULT_LIMIT,
    };
    let page = match read_output_page(&snap.output_path, offset, limit) {
        Ok(p) => p,
        Err(e) => return ToolOutput::err(e),
    };
    let exit_note = match snap.exit_code {
        Some(code) => format!(" exit={code}"),
        None => String::new(),
    };
    let header = format!(
        "# bg {} [{}{}] — {} lines",
        snap.bg_id,
        snap.status.as_str(),
        exit_note,
        page.total_lines
    );
    ToolOutput::ok(format!("{header}\n{}", page.content))
}

async fn run_stop(session_id: &str, store: Option<&Arc<dyn Store>>, input: &Value) -> ToolOutput {
    let id = match input.get("id").and_then(|v| v.as_str()) {
        Some(id) if !id.is_empty() => id,
        _ => return ToolOutput::err("bg stop requires an id"),
    };
    match crate::runner::bg_shell::cancel_bg_shell(session_id, id, store).await {
        StopOutcome::Stopped => ToolOutput::ok(format!("stopped bg {id}")),
        StopOutcome::AlreadyFinished(st) => {
            ToolOutput::ok(format!("bg {id} already {}", st.as_str()))
        }
        StopOutcome::NotFound => {
            ToolOutput::err(format!("no background shell {id} in this session"))
        }
    }
}

#[cfg(all(test, unix))]
#[path = "bg_tool_tests.rs"]
mod tests;

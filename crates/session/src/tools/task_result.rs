//! Read a persisted subagent result back out of the store (`task_result`).
//!
//! The parent transcript only ever carries a capped head of a subagent's
//! final result (`truncate_result`, default 32k chars); the full text lives
//! in `subagent_tasks` (store v43 contract: one row per
//! `(parent_session_id, task_id)`, alias in `name`). When the truncation
//! notice names a `task_id`, this tool pages the rest out of the store with
//! `read`'s exact window semantics (numbered lines, tab expansion, one token
//! budget, resume footer) via `line_window`.
//!
//! Scope: a session may only read its OWN tasks (the lookup is keyed by the
//! `(parent_session_id, task_id)` identity pair). Registry entry is a schema
//! stub — execution is dispatched by the runner, which is the only place the
//! session's store handle is reachable.

use anyhow::Result;
use async_trait::async_trait;
use opencoder_core::{json, Tool, ToolContext, ToolOutput};
use opencoder_store::{Store, SubagentStatus};
use serde_json::Value;

use super::line_window::render_line_window;

/// Default number of lines returned when no `limit` is specified.
const DEFAULT_LIMIT: usize = 200;
/// Maximum number of lines per call.
const MAX_LIMIT: usize = 1000;

pub struct TaskResultTool;

#[async_trait]
impl Tool for TaskResultTool {
    fn name(&self) -> &str {
        "task_result"
    }
    fn description(&self) -> &str {
        "Reads the stored full result of a subagent task launched in this session (task tool). \
         Use it when a subagent's returned result was truncated: the truncation notice names the \
         task_id and the offset to continue from. Read-window semantics match the read tool \
         (numbered lines, token budget, offset pagination)."
    }
    fn parameters(&self) -> Value {
        let mut props = serde_json::Map::new();
        props.insert(
            "task_id".into(),
            json::prop_str(
                "The task_id named in the truncation notice (or the task tool call id).",
            ),
        );
        props.insert(
            "offset".into(),
            serde_json::json!({ "type": "integer", "description": "Starting 1-based line number (optional, default 1)." }),
        );
        props.insert(
            "limit".into(),
            serde_json::json!({ "type": "integer", "description": "Max lines to return (optional, default 200, max 1000)." }),
        );
        json::object_schema(Value::Object(props), &["task_id"])
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        Ok(ToolOutput::err(
            "task_result tool is handled by the runner and should not be called directly",
        ))
    }
}

/// Runner entry point: resolve the task row for THIS session and render the
/// requested window of its stored result. All rejections are model-visible
/// strings that name the way out (or tell the model to stop polling).
pub(crate) async fn run(
    store: Option<&std::sync::Arc<dyn Store>>,
    session_id: &str,
    input: &Value,
) -> ToolOutput {
    let Some(store) = store else {
        return ToolOutput::err("results are not persisted in this session");
    };
    let task_id = match input.get("task_id").and_then(|v| v.as_str()) {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => return ToolOutput::err("task_result requires a task_id"),
    };

    // The identity contract is (parent_session_id, task_id): the lookup is
    // keyed by that pair, so another session's task id can never be probed
    // through this tool (it reads as "no such task") -- not even when that
    // other session reused this very id.
    let record = match store
        .get_subagent_task_in_parent(session_id, &task_id)
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            return ToolOutput::err(format!("no subagent task {task_id} in this session"));
        }
        Err(e) => return ToolOutput::err(format!("task_result: store read failed: {e:#}")),
    };
    if record.status == SubagentStatus::Running && record.result.is_none() {
        return ToolOutput::err("still running; delivered when it finishes — do not poll");
    }
    let result = record.result.as_deref().unwrap_or("");
    let offset = input
        .get("offset")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .max(1) as usize;
    // A limit below 1 is a rejected input rather than an empty window: the
    // model asked for nothing and would only re-ask. A non-integer falls
    // back to the default, the same leniency as `read`.
    let limit = match input.get("limit").and_then(|v| v.as_i64()) {
        Some(n) if n < 1 => {
            return ToolOutput::err("task_result: limit must be at least 1");
        }
        Some(n) => (n as usize).min(MAX_LIMIT),
        None => DEFAULT_LIMIT,
    };

    let lines: Vec<&str> = result.lines().collect();
    let (window, meta) = render_line_window(&lines, offset, limit);
    let status = record.status.as_str();
    let name = record.name.as_deref().unwrap_or(&record.task_id);
    let header = format!(
        "# subagent \"{name}\" [{}] — {status}, {} lines",
        record.agent, meta.total_lines
    );
    ToolOutput::ok(format!("{header}\n{window}"))
}

#[cfg(test)]
#[path = "task_result_tests.rs"]
mod tests;

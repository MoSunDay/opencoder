//! Session-scoped detached background shell launcher.
//!
//! Spawns a host shell process immediately in the background with Operator
//! privilege drop, PGID isolation, private output streaming, and an optional
//! completion hook for the session runner's `BackgroundHub`.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::message::now_ms;
use opencoder_core::platform::RunAsIdentity;
use opencoder_core::{ToolContext, ToolOutput};
use tokio_util::sync::CancellationToken;

use crate::tools::command::{merge_streams, spawn_shell_process, SpawnedShell};

#[path = "bg_registry.rs"]
mod registry;

use registry::{
    active_running_count, generate_bg_id, store, BgShellEntry, BgShellMutable, MAX_ACTIVE_BG_SHELLS,
};
pub use registry::{
    clear_for_session, get_for_session, list_for_session, stop_all_for_session, stop_for_session,
    BgShellSnapshot, BgShellStatus, StopOutcome,
};

/// Terminal payload delivered to an optional runner completion hook.
#[derive(Debug, Clone)]
pub struct BgShellExit {
    pub bg_id: String,
    pub session_id: String,
    pub command: String,
    pub output_path: PathBuf,
    pub status: BgShellStatus,
    pub exit_code: Option<i32>,
    pub output: ToolOutput,
    pub completed_at_ms: i64,
}

/// Input parameters for launching a detached background shell.
pub(crate) struct BgLaunchRequest<'a> {
    pub session_id: &'a str,
    pub command: &'a str,
    pub workdir: &'a Path,
    pub run_as: Option<&'a RunAsIdentity>,
    pub ctx: &'a ToolContext,
    pub parent_cancel: Option<CancellationToken>,
    pub on_exit: Option<Box<dyn FnOnce(BgShellExit) + Send + 'static>>,
}

/// Immediate launch receipt returned before the command finishes.
#[derive(Debug, Clone)]
pub struct BgLaunchReceipt {
    pub bg_id: String,
    pub pid: u32,
    pub output_path: PathBuf,
    pub started_at_ms: i64,
    pub ack: String,
}

fn bg_output_path(session_id: &str, bg_id: &str) -> PathBuf {
    let tag: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(12)
        .collect();
    let tag = if tag.is_empty() { "sess" } else { &tag };
    std::env::temp_dir().join(format!("opencoder_bg_{tag}_{bg_id}.output"))
}

/// Whether a `bash`/`powershell` tool input requested detached execution.
/// Mirrors `runner::execute::background_requested` (`true` only; unset/false/non-bool stay inline).
pub fn background_requested(input: &serde_json::Value) -> bool {
    input
        .get("background")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Launch a shell command immediately in the background under `(session_id, bg_id)`.
pub(crate) async fn launch(req: BgLaunchRequest<'_>) -> Result<BgLaunchReceipt, String> {
    if req.command.trim().is_empty() {
        return Err("empty command".into());
    }
    if active_running_count() >= MAX_ACTIVE_BG_SHELLS {
        return Err(format!(
            "background_process_limit_exceeded: at most {MAX_ACTIVE_BG_SHELLS} background {} commands may run",
            opencoder_core::platform::shell::tool_name()
        ));
    }

    let bg_id = generate_bg_id(req.session_id);
    let out_path = bg_output_path(req.session_id, &bg_id);
    let file = opencoder_core::platform::fs::create_private_file(&out_path)
        .map_err(|e| format!("cannot create background output: {e}"))?;

    let spawned = match spawn_shell_process(req.command, req.workdir, req.run_as, req.ctx).await {
        Ok(Ok(s)) => s,
        Ok(Err(err)) => {
            let _ = std::fs::remove_file(&out_path);
            return Err(err);
        }
        Err(err) => {
            let _ = std::fs::remove_file(&out_path);
            return Err(format!("{err:#}"));
        }
    };

    let SpawnedShell {
        pid,
        mut child,
        mut process_group,
        state,
        stdout_task,
        stderr_task,
    } = spawned;

    let attach_res = state.lock().unwrap().attach_file(file);
    if let Err(err) = attach_res {
        process_group.terminate();
        let _ = child.wait().await;
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            let _ = stdout_task.await;
            let _ = stderr_task.await;
        })
        .await;
        let _ = std::fs::remove_file(&out_path);
        return Err(format!("cannot write background output: {err}"));
    }

    let started_at_ms = now_ms();
    let cancel = match req.parent_cancel {
        Some(parent) => parent.child_token(),
        None => CancellationToken::new(),
    };
    let entry = Arc::new(BgShellEntry {
        bg_id: bg_id.clone(),
        session_id: req.session_id.to_string(),
        command: req.command.to_string(),
        workdir: req.workdir.to_path_buf(),
        pid,
        output_path: out_path.clone(),
        started_at_ms,
        cancel: cancel.clone(),
        state: Mutex::new(BgShellMutable {
            status: BgShellStatus::Running,
            exit_code: None,
            completed_at_ms: None,
            output_bytes: 0,
        }),
    });

    store().lock().unwrap().insert(
        (req.session_id.to_string(), bg_id.clone()),
        Arc::clone(&entry),
    );

    let entry_bg = Arc::clone(&entry);
    let on_exit = req.on_exit;
    tokio::spawn(async move {
        let output_limit = state.lock().unwrap().output_limit_token();
        let (exit_status, was_cancelled) = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                process_group.terminate();
                (child.wait().await, true)
            }
            _ = output_limit.cancelled() => {
                process_group.terminate();
                (child.wait().await, false)
            }
            status = child.wait() => (status, false),
        };

        process_group.terminate();
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            let _ = stdout_task.await;
            let _ = stderr_task.await;
        })
        .await;

        let exit_code = if was_cancelled {
            None
        } else {
            Some(exit_status.ok().and_then(|s| s.code()).unwrap_or(-1))
        };

        let (stdout, stderr, limit_err) = {
            let mut st = state.lock().unwrap();
            st.detach_file();
            (
                String::from_utf8_lossy(&st.stdout_buf).to_string(),
                String::from_utf8_lossy(&st.stderr_buf).to_string(),
                st.output_limit_error().map(str::to_string),
            )
        };

        if let Some(code) = exit_code {
            if code != 0 && limit_err.is_none() {
                if let Ok(mut f) = OpenOptions::new().append(true).open(&entry_bg.output_path) {
                    let _ = write!(f, "\n[exit code: {code}]");
                }
            }
        }

        let status = if was_cancelled {
            BgShellStatus::Cancelled
        } else if limit_err.is_some() || exit_code != Some(0) {
            BgShellStatus::Failed
        } else {
            BgShellStatus::Completed
        };

        let completed_at_ms = now_ms();
        let output_bytes = std::fs::metadata(&entry_bg.output_path)
            .map(|m| m.len())
            .unwrap_or(0);
        {
            let mut st = entry_bg.state.lock().unwrap();
            st.status = status;
            st.exit_code = exit_code;
            st.completed_at_ms = Some(completed_at_ms);
            st.output_bytes = output_bytes;
        }

        if let Some(cb) = on_exit {
            let output = build_exit_output(
                &stdout,
                &stderr,
                limit_err.as_deref(),
                exit_code,
                was_cancelled,
            );
            cb(BgShellExit {
                bg_id: entry_bg.bg_id.clone(),
                session_id: entry_bg.session_id.clone(),
                command: entry_bg.command.clone(),
                output_path: entry_bg.output_path.clone(),
                status,
                exit_code,
                output,
                completed_at_ms,
            });
        }
    });

    let ack = format!(
        "bg {bg_id} started (pid {pid}). Result arrives on exit; do not poll. Use bg to read/stop."
    );
    Ok(BgLaunchReceipt {
        bg_id,
        pid,
        output_path: out_path,
        started_at_ms,
        ack,
    })
}

fn build_exit_output(
    stdout: &str,
    stderr: &str,
    limit_err: Option<&str>,
    exit_code: Option<i32>,
    was_cancelled: bool,
) -> ToolOutput {
    if was_cancelled {
        let streams = merge_streams(stdout, stderr);
        let content = if streams.is_empty() {
            "(cancelled)".to_string()
        } else {
            format!("{streams}\n[cancelled]")
        };
        return ToolOutput::err(content);
    }
    if let Some(err) = limit_err {
        return ToolOutput::err(err.to_string());
    }
    let streams = merge_streams(stdout, stderr);
    let code = exit_code.unwrap_or(-1);
    if code == 0 {
        ToolOutput::ok(if streams.is_empty() {
            "(no output)".to_string()
        } else {
            streams
        })
    } else if streams.is_empty() {
        ToolOutput::err(format!("(no output)\n[exit code: {code}]"))
    } else {
        ToolOutput::err(format!("{streams}\n[exit code: {code}]"))
    }
}

#[cfg(all(test, unix))]
#[path = "bg_launch_tests.rs"]
mod tests;

//! Session-scoped background shell lifecycle bridge for the runner.
//!
//! Wires `tools::bash::bg_launch` into:
//! - durable `Store` rows (`create_bg_shell` / `complete_bg_shell` / `cancel_bg_shell`),
//! - non-droppable `SessionEvent::BgShellStart` / `BgShellEnd` frames (with
//!   `ChannelSink::missing_bg_shell_terminal_frame` fallback under saturation),
//! - unified `BackgroundHub` pending accounting and `BackgroundGuard` cleanup,
//! - shared single-shell cancel/inspection API for the `bg` tool, TUI `/bg`,
//!   and Web `/api/sessions/:id/bg`.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use opencoder_core::message::now_ms;
use opencoder_core::{ToolContext, ToolOutput};
use opencoder_store::{BgShellRecord, BgShellStatus as StoreBgShellStatus, Store};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::bg::{
    synthesized_bg_shell_terminal_frame, BackgroundDone, BackgroundHub, BackgroundKind,
    ChannelSink, Incoming, SubagentSink,
};
use super::emit;
use super::event::{SessionEvent, Sink};
use crate::tools::bash::bg_launch::{
    self, BgLaunchRequest, BgShellExit, BgShellSnapshot, BgShellStatus, StopOutcome,
};
use crate::SessionState;

const SUMMARY_MAX_CHARS: usize = 160;

/// List live in-process background shells owned by `session_id`.
pub fn list_live_bg_shells(session_id: &str) -> Vec<BgShellSnapshot> {
    bg_launch::list_for_session(session_id)
}

/// Look up one live in-process background shell owned by `session_id`.
pub fn get_live_bg_shell(session_id: &str, bg_id: &str) -> Option<BgShellSnapshot> {
    bg_launch::get_for_session(session_id, bg_id)
}

/// Cancel one background shell scoped strictly to `session_id`.
///
/// Shared by the `bg` tool, TUI `/bg`, and Web API. Terminates the live
/// process group if running; falls back to persisting `Cancelled` on a stale
/// store row when the shell predates this process.
pub async fn cancel_bg_shell(
    session_id: &str,
    bg_id: &str,
    store: Option<&Arc<dyn Store>>,
) -> StopOutcome {
    match bg_launch::stop_for_session(session_id, bg_id) {
        StopOutcome::Stopped => {
            if let Some(store) = store {
                let _ = store
                    .cancel_bg_shell(session_id, bg_id, Some("cancelled"))
                    .await;
            }
            StopOutcome::Stopped
        }
        StopOutcome::AlreadyFinished(st) => StopOutcome::AlreadyFinished(st),
        StopOutcome::NotFound => {
            if let Some(store) = store {
                if let Ok(Some(rec)) = store.get_bg_shell_in_session(session_id, bg_id).await {
                    if rec.status.is_terminal() {
                        let st = match rec.status {
                            StoreBgShellStatus::Running => BgShellStatus::Running,
                            StoreBgShellStatus::Completed => BgShellStatus::Completed,
                            StoreBgShellStatus::Failed => BgShellStatus::Failed,
                            StoreBgShellStatus::Cancelled => BgShellStatus::Cancelled,
                        };
                        return StopOutcome::AlreadyFinished(st);
                    }
                    if let Err(err) = store
                        .cancel_bg_shell(session_id, bg_id, Some("cancelled by user"))
                        .await
                    {
                        tracing::warn!(
                            session_id = %session_id,
                            bg_id = %bg_id,
                            error = %err,
                            "bg_shell: cancel fallback store write failed"
                        );
                    }
                    return StopOutcome::Stopped;
                }
            }
            StopOutcome::NotFound
        }
    }
}

/// Terminate every live background shell owned by `session_id`, wait briefly
/// for process-group reaping, and converge durable `Running` rows to `Cancelled`.
/// Never touches any other session's shells.
pub async fn cancel_all_bg_shells(
    session_id: &str,
    store: Option<&Arc<dyn Store>>,
) -> Vec<String> {
    let mut ids: Vec<String> = bg_launch::list_for_session(session_id)
        .into_iter()
        .filter(|s| !s.status.is_terminal())
        .map(|s| s.bg_id)
        .collect();
    let mut seen: HashSet<String> = ids.iter().cloned().collect();
    if let Some(store) = store {
        if let Ok(rows) = store.list_bg_shells(session_id).await {
            for row in rows {
                if !row.status.is_terminal() && seen.insert(row.bg_id.clone()) {
                    ids.push(row.bg_id);
                }
            }
        }
    }

    let _ = bg_launch::stop_all_for_session(session_id);
    if !ids.is_empty() {
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            while bg_launch::list_for_session(session_id)
                .iter()
                .any(|s| !s.status.is_terminal())
            {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await;
    }

    if let Some(store) = store {
        for bg_id in &ids {
            let _ = store
                .cancel_bg_shell(session_id, bg_id, Some("cancelled"))
                .await;
        }
    }
    ids
}

/// Hard-cancel cleanup hook: kill and reap all live `/bg` shells of `session`,
/// persist `Cancelled`, forward any buffered `BgShellEnd` frames, and synthesize
/// missing terminal frames so UI surfaces never show ghost running shells.
pub(crate) async fn cleanup_on_hard_cancel(
    session: &SessionState,
    rx: &mut mpsc::Receiver<Incoming>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
) {
    let has_live = !bg_launch::list_for_session(&session.id)
        .iter()
        .all(|s| s.status.is_terminal());
    if session.background.pending_counts().1 == 0 && !has_live {
        return;
    }
    let cancelled_ids = cancel_all_bg_shells(&session.id, session.store.as_ref()).await;
    let mut ended: HashSet<String> = HashSet::new();
    while let Ok(frame) = rx.try_recv() {
        if let Incoming::Event(ev) = frame {
            if let SessionEvent::BgShellEnd { id, .. } = &ev {
                ended.insert(id.clone());
            }
            on_event(ev);
        }
    }
    let now = now_ms();
    for bg_id in &cancelled_ids {
        session.background.mark_delivered(bg_id);
        if !ended.contains(bg_id) {
            on_event(synthesized_bg_shell_terminal_frame(
                bg_id,
                false,
                true,
                None,
                "cancelled",
                now,
            ));
        }
    }
}

/// Launch a background shell for `session` and wire it into `BackgroundHub`,
/// `Store`, and the event stream before returning the immediate ack.
pub(crate) async fn dispatch(
    session: &SessionState,
    workdir: &Path,
    command: &str,
    ctx: &ToolContext,
    sink: &Sink<'_>,
) -> ToolOutput {
    let shell_cancel = match &session.cancel {
        Some(parent) => parent.child_token(),
        None => CancellationToken::new(),
    };
    let (ready_tx, ready_rx) = oneshot::channel::<()>();
    let hub = Arc::clone(&session.background);
    let tx = hub.sender();
    let store = session.store.clone();

    let receipt = match bg_launch::launch(BgLaunchRequest {
        session_id: &session.id,
        command,
        workdir,
        run_as: session.harness.run_as.as_ref(),
        ctx,
        parent_cancel: Some(shell_cancel.clone()),
        on_exit: Some(Box::new(move |exit| {
            tokio::spawn(async move {
                // Guarantee registration (`spawn_shell_started`), `create_bg_shell`,
                // and `BgShellStart` always precede exit persistence, `BgShellEnd`,
                // and `Incoming::Done` even for sub-millisecond commands.
                let _ = ready_rx.await;
                finish_bg_shell(exit, hub, tx, store).await;
            });
        })),
    })
    .await
    {
        Ok(r) => r,
        Err(err) => return ToolOutput::err(err),
    };

    session.background.spawn_shell_started(&receipt.bg_id);
    session
        .background
        .register_cancel(&receipt.bg_id, shell_cancel);

    let output_path = receipt.output_path.to_string_lossy().into_owned();
    let workdir_str = workdir.to_string_lossy().into_owned();
    if let Some(store) = &session.store {
        let rec = BgShellRecord {
            bg_id: receipt.bg_id.clone(),
            session_id: session.id.clone(),
            command: command.to_string(),
            workdir: workdir_str.clone(),
            pid: receipt.pid,
            status: StoreBgShellStatus::Running,
            exit_code: None,
            output_path: output_path.clone(),
            started_at: receipt.started_at_ms,
            completed_at: None,
            summary: None,
        };
        if let Err(err) = store.create_bg_shell(&rec).await {
            tracing::warn!(
                session_id = %session.id,
                bg_id = %receipt.bg_id,
                error = %err,
                "bg_shell: persisting start record failed"
            );
        }
    }

    emit(
        sink,
        SessionEvent::BgShellStart {
            id: receipt.bg_id.clone(),
            command: command.to_string(),
            workdir: workdir_str,
            pid: receipt.pid,
            output_path,
            started_at_ms: receipt.started_at_ms,
        },
    );

    let _ = ready_tx.send(());
    ToolOutput::ok(receipt.ack)
}

async fn finish_bg_shell(
    exit: BgShellExit,
    hub: Arc<BackgroundHub>,
    tx: mpsc::Sender<Incoming>,
    store: Option<Arc<dyn Store>>,
) {
    hub.remove_cancel(&exit.bg_id);

    let ok = exit.status == BgShellStatus::Completed;
    let cancelled = exit.status == BgShellStatus::Cancelled;
    let summary = summarize_exit(&exit);

    if let Some(store) = &store {
        let res = if cancelled {
            store
                .cancel_bg_shell(&exit.session_id, &exit.bg_id, Some(&summary))
                .await
        } else {
            store
                .complete_bg_shell(
                    &exit.session_id,
                    &exit.bg_id,
                    ok,
                    exit.exit_code,
                    Some(&summary),
                )
                .await
        };
        if let Err(err) = res {
            tracing::warn!(
                session_id = %exit.session_id,
                bg_id = %exit.bg_id,
                error = %err,
                "bg_shell: persisting terminal state failed"
            );
        }
    }

    let channel_sink = ChannelSink::new(tx.clone());
    channel_sink.emit(SessionEvent::BgShellEnd {
        id: exit.bg_id.clone(),
        ok,
        cancelled,
        exit_code: exit.exit_code,
        summary: summary.clone(),
        completed_at_ms: exit.completed_at_ms,
    });
    if let Some(fallback) = channel_sink.missing_bg_shell_terminal_frame(
        &exit.bg_id,
        ok,
        cancelled,
        exit.exit_code,
        &summary,
        exit.completed_at_ms,
    ) {
        let _ = tx.send(Incoming::Event(fallback)).await;
    }

    let output_path = exit.output_path.to_string_lossy().into_owned();
    let persisted = store.is_some() || exit.output_path.exists();
    let _ = tx
        .send(Incoming::Done(BackgroundDone {
            call_id: exit.bg_id,
            output: exit.output,
            name: None,
            persisted,
            kind: BackgroundKind::Shell {
                exit_code: exit.exit_code,
                cancelled,
                output_path,
            },
        }))
        .await;
}

fn summarize_exit(exit: &BgShellExit) -> String {
    if exit.status == BgShellStatus::Cancelled {
        return "cancelled".to_string();
    }
    let first_line = exit
        .output
        .content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty());
    let raw = match first_line {
        Some(line) if line != "(no output)" => line.to_string(),
        _ => match exit.exit_code {
            Some(0) => "exit 0".to_string(),
            Some(code) => format!("exit {code}"),
            None => exit.status.as_str().to_string(),
        },
    };
    if raw.chars().count() <= SUMMARY_MAX_CHARS {
        raw
    } else {
        let head: String = raw.chars().take(SUMMARY_MAX_CHARS - 1).collect();
        format!("{head}…")
    }
}

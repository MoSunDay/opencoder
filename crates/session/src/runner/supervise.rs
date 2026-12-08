//! Two-phase supervision of a running subagent future.
//!
//! Phase 1 races the child against the parent's interrupt signals and an
//! activity-reset idle deadline; Phase 2 does NOT drop the child when a signal
//! wins -- it grants a grace window for the child's own cleanup (mark the task
//! Cancelled, emit SubagentEnd, prune its registry entries) and only then
//! force-cancels a wedged child.
//!
//! Deliberately free of `SessionState` borrows: everything the loop touches
//! is snapshotted into [`SuperviseCtx`] (Arc handles + tokens), and the child
//! reports through any [`SubagentSink`]. A child future borrows its inputs for
//! its whole lifetime, so the loop cannot borrow the parent session itself.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::ToolOutput;
use opencoder_store::Store;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{SessionEvent, SessionState, SharedCancel};

use super::execute::fmt_dur;
use super::SubagentSink;

/// Which interrupt/timeout signal won the Phase-1 race against a running
/// subagent. Determines the grace-drain behaviour and the synthesized error
/// message if the subagent cannot clean up in time.
pub(crate) enum TaskSignal {
    Timeout,
    TurnCancel,
    HardCancel,
}

/// Arc-only snapshot of what the supervisor needs while the child future is
/// alive: the store and the three child registries (grace-expiry fallback),
/// the parent's two interrupt tokens (Phase-1 arms), its session id (half of
/// the task-write identity) and the deadlines.
pub(crate) struct SuperviseCtx {
    pub store: Option<Arc<dyn Store>>,
    pub child_cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
    pub child_turn_cancels: Arc<Mutex<HashMap<String, SharedCancel>>>,
    pub child_steer_gates: Arc<Mutex<HashMap<String, Arc<crate::SubagentSteerGate>>>>,
    pub parent_cancel: Option<CancellationToken>,
    pub parent_turn_cancel: Option<SharedCancel>,
    pub call_id: String,
    /// The owning session's id: every task write is keyed by the identity
    /// pair `(parent_session_id, task_id)`, so a task id another session
    /// reused can never be touched from here.
    pub parent_id: String,
    pub task_dur: Duration,
    pub drain: Duration,
}

impl SuperviseCtx {
    /// Grab the Arc handles, tokens and deadlines from the parent session.
    pub(crate) fn snapshot(session: &SessionState, call_id: &str) -> Self {
        Self {
            store: session.store.clone(),
            child_cancels: session.child_cancels.clone(),
            child_turn_cancels: session.child_turn_cancels.clone(),
            child_steer_gates: session.child_steer_gates.clone(),
            parent_cancel: session.cancel.clone(),
            parent_turn_cancel: session.turn_cancel.clone(),
            call_id: call_id.to_string(),
            parent_id: session.id.clone(),
            task_dur: session.config.task_timeout(),
            drain: session.config.subagent_drain(),
        }
    }
}

/// Token-only equivalent of `steer::await_cancel`: resolves when the parent's
/// hard-cancel token fires; never resolves when there is none, so the
/// `select!` arm stays dormant.
async fn cancel_fut(token: Option<CancellationToken>) {
    match token {
        Some(t) => t.cancelled().await,
        None => std::future::pending().await,
    }
}

/// Token-only equivalent of `steer::await_turn_cancel` for the parent's
/// shared (resettable) turn token. Clones the inner token out before awaiting
/// so the lock is never held across the await.
async fn turn_cancel_fut(token: Option<SharedCancel>) {
    let token = token.and_then(|t| t.lock().ok().map(|g| g.clone()));
    match token {
        Some(tc) => tc.cancelled().await,
        None => std::future::pending().await,
    }
}

/// Supervise one running subagent future (`sub`) on behalf of the parent
/// described by `ctx`. `act_rx` receives a unit per child event and resets
/// the idle deadline; `timed_out` is the shared flag the child's post-run
/// check reads to tell a timeout from a parent steer.
pub(crate) async fn supervise<'a, S: SubagentSink>(
    ctx: SuperviseCtx,
    sub: Pin<Box<dyn Future<Output = ToolOutput> + Send + 'a>>,
    mut act_rx: mpsc::Receiver<()>,
    sink: &S,
    timed_out: Arc<AtomicBool>,
) -> ToolOutput {
    let SuperviseCtx {
        store,
        child_cancels,
        child_turn_cancels,
        child_steer_gates,
        parent_cancel,
        parent_turn_cancel,
        call_id,
        parent_id,
        task_dur,
        drain,
    } = ctx;
    let mut sub = sub;
    let mut hard_cancel_fut = std::pin::pin!(cancel_fut(parent_cancel));
    let mut turn_cancel_fut = std::pin::pin!(turn_cancel_fut(parent_turn_cancel));
    let mut deadline = std::pin::pin!(tokio::time::sleep(task_dur));

    // Phase 1: if the subagent finishes naturally, return its output. If a
    // signal fires, fall through to Phase 2. Using `&mut sub` (borrow)
    // instead of `sub` (move) ensures the future is NOT dropped when a
    // signal wins -- it survives for Phase 2.
    //
    // This is a loop (not a single `select!`) so child activity can reset
    // the idle deadline repeatedly: as long as the subagent keeps producing
    // events it may run indefinitely; only a stalled step with no event for
    // `task_dur` trips Timeout. Biased ordering -- cancel > activity >
    // timeout > sub -- ensures a racing activity always wins the reset over
    // a simultaneously-elapsed deadline, avoiding false timeouts at the edge.
    //
    // `activity_alive` disables the activity arm once the sender drops: a
    // closed mpsc receiver resolves with `None` instantly forever, and
    // under biased ordering that would starve `sub` (it would win every
    // poll, preventing the subagent future from ever resolving). The child
    // drops its sender when its run_loop returns (it then just flushes
    // events + writes the DB result), so once the channel closes we let the
    // deadline / sub / cancel arms settle the race.
    let mut activity_alive = true;
    let signal: TaskSignal = loop {
        tokio::select! {
            biased;
            _ = &mut hard_cancel_fut => break TaskSignal::HardCancel,
            _ = &mut turn_cancel_fut => break TaskSignal::TurnCancel,
            res = act_rx.recv(), if activity_alive => match res {
                Some(()) => deadline.as_mut().reset(tokio::time::Instant::now() + task_dur),
                None => activity_alive = false,
            },
            _ = &mut deadline => break TaskSignal::Timeout,
            o = &mut sub => return o,
        }
    };

    // Phase 2: the child's hard-cancel token is a child_token() of the
    // parent's cancel, so a hard interrupt already cascaded and the child
    // breaks at its next check-point. A turn-level interrupt uses an
    // independent token (not cascaded), so fire it explicitly so the child
    // can drain promptly instead of waiting for its LLM turn to finish.
    // A timeout fires no token of its own in Phase 1, so fire the child's
    // hard-cancel here so it stops promptly instead of running blind
    // through the drain window (and silently marking itself Completed).
    if matches!(signal, TaskSignal::TurnCancel) {
        crate::fire_child_turn_cancel(&child_turn_cancels, &call_id);
    }
    if matches!(signal, TaskSignal::Timeout) {
        // D1: flag this as a *timeout*, not a parent steer, before the
        // Phase-2 await so the child's post-run cancelled branch reports the
        // right summary + DB status. Both a timeout and a steer fire the
        // child's hard-cancel token, so this flag is the only way to tell
        // them apart.
        timed_out.store(true, Ordering::SeqCst);
        crate::fire_child_cancel(&child_cancels, &call_id);
    }
    match tokio::time::timeout(drain, &mut sub).await {
        // Subagent finished its cleanup: task is Cancelled (or Completed),
        // SubagentEnd was emitted, registries pruned. Return its result.
        Ok(o) => {
            // On timeout the child's cleanup may have marked the task
            // Completed or Failed (it had no way to know a timeout
            // occurred). Override to Cancelled so the status reflects
            // reality, and surface the timeout error to the parent.
            if matches!(signal, TaskSignal::Timeout) {
                if let Some(store) = &store {
                    let _ = store.cancel_subagent_task(&parent_id, &call_id).await;
                }
                return ToolOutput::err(timeout_message(task_dur));
            }
            o
        }
        // Grace expired: the child is wedged. Force the task to Cancelled
        // so it is never stuck Running, prune the stale entries, and emit a
        // terminal SubagentEnd so the UI clears the subagent panel.
        Err(_elapsed) => {
            force_cancel_subagent(
                store,
                child_cancels,
                child_turn_cancels,
                child_steer_gates,
                sink,
                &parent_id,
                &call_id,
            )
            .await;
            match signal {
                TaskSignal::Timeout => ToolOutput::err(timeout_message(task_dur)),
                TaskSignal::TurnCancel => ToolOutput::err("turn interrupted"),
                TaskSignal::HardCancel => ToolOutput::err("interrupted"),
            }
        }
    }
}

fn timeout_message(task_dur: Duration) -> String {
    format!(
        "subagent timed out after {} without completing",
        fmt_dur(task_dur)
    )
}

/// Force a wedged subagent task into a terminal Cancelled state when the grace
/// drain window expires. The subagent's own cleanup path did not run in time,
/// so we replicate its critical side-effects: mark the DB task Cancelled,
/// remove the stale registry entries (keyed by call_id, so they are harmless
/// but pruning keeps the maps tidy), and emit a terminal SubagentEnd so the UI
/// clears the subagent panel. The caller synthesizes the ToolOutput message.
/// `parent_id` completes the task's identity pair for the store write.
pub(crate) async fn force_cancel_subagent<S: SubagentSink>(
    store: Option<Arc<dyn Store>>,
    child_cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
    child_turn_cancels: Arc<Mutex<HashMap<String, SharedCancel>>>,
    child_steer_gates: Arc<Mutex<HashMap<String, Arc<crate::SubagentSteerGate>>>>,
    sink: &S,
    parent_id: &str,
    call_id: &str,
) {
    if let Some(store) = &store {
        let _ = store.cancel_subagent_task(parent_id, call_id).await;
    }
    if let Ok(mut map) = child_cancels.lock() {
        map.remove(call_id);
    }
    if let Ok(mut map) = child_turn_cancels.lock() {
        map.remove(call_id);
    }
    if let Ok(mut map) = child_steer_gates.lock() {
        if let Some(gate) = map.remove(call_id) {
            gate.force_close();
        }
    }
    sink.emit(SessionEvent::SubagentEnd {
        id: call_id.to_string(),
        ok: false,
        cancelled: true,
        summary: "(cancelled)".to_string(),
    });
}

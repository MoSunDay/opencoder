//! Plumbing for background (detached) subagents.
//!
//! A background subagent outlives the tool call that spawned it, so it cannot
//! borrow the parent's `on_event` closure: that closure is shared as a
//! [`Sink<'a>`], whose lifetime is bound to the caller's stack frame (see
//! `event::Sink`). A detached task owns no such borrow, so it reports through
//! [`BackgroundHub`] instead: UI frames go in as [`Incoming::Event`] and the
//! final result as [`Incoming::Done`].
//!
//! Both ride ONE bounded mpsc channel, so ordering holds by construction:
//! every frame a child emits is queued before the `Done` that carries its
//! result, and the parent `run_loop` (which holds the receiver returned by
//! [`BackgroundHub::begin_run`]) forwards each frame to its own `on_event`
//! before it consumes that result (`bg_wait`). Every new run swaps in a fresh
//! channel pair, so a stale task from an earlier run fails its send instead
//! of leaking into the new run's stream.
//!
//! Serial delivery: results are injected into the parent transcript ONE per
//! LLM round. When several children report in the same tick, the first result
//! is injected and the rest are PARKED in the hub's stash
//! ([`BackgroundHub::stash_done`] / [`BackgroundHub::pop_stashed`]) without
//! being counted as delivered, so the pending set keeps them alive and the
//! run loop stays up until each has really been injected in a round of its
//! own (`bg_wait::deliver_pending`). The stash belongs to the run: a fresh
//! run and a hard cancel both drop it.
//!
//! Pending accounting is KEYED by `call_id` ([`BackgroundHub::pending_ids`]),
//! not counted: delivery names the id it answers, so a `Done` for an unknown
//! id (a duplicate of an already-injected result, or one already recovered
//! from the task row) is dropped instead of injected twice, and a parked wait
//! can reconcile the outstanding ids against the store (`bg_recover`) when a
//! `Done` never arrives.
//!
//! Terminal-frame guarantee: `try_send` may shed the child's own
//! `SubagentEnd` when the channel is saturated, which would leave the UI row
//! "running" after the result landed. The sink records whether a terminal
//! frame got through ([`ChannelSink::terminal_enqueued`]); the detached task
//! consults it before sending `Done` and awaited-sends a synthesized
//! `SubagentEnd` first when none did ([`ChannelSink::missing_terminal_frame`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use opencoder_core::ToolOutput;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio_util::sync::CancellationToken;

use super::event::{SessionEvent, Sink};

/// Bound of the background channel. Wide enough for a child's frame burst;
/// beyond it, droppable frames are shed first (see [`is_droppable`]).
pub(crate) const CHANNEL_CAPACITY: usize = 512;

/// Final result of one background subagent, delivered as [`Incoming::Done`].
/// `call_id` identifies the spawning tool call (UI display and the delivery
/// announcement); the model-visible message carries `output` only. `name` is
/// the stored alias (subagent v43) for the delivery header; `persisted` says
/// the full result is readable back via `task_result`, so a truncated delivery
/// can carry the continuation pointer.
/// Source kind of a finished background task delivered through [`BackgroundHub`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BackgroundKind {
    Subagent,
    Shell {
        exit_code: Option<i32>,
        cancelled: bool,
        output_path: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingKind {
    Subagent,
    Shell,
}

#[derive(Debug, Clone)]
pub(crate) struct BackgroundDone {
    pub call_id: String,
    pub output: ToolOutput,
    pub name: Option<String>,
    pub persisted: bool,
    pub kind: BackgroundKind,
}

/// Identity of a persisted subagent result: the `task_id` the parent passes
/// back to `task_result` to page the full text out of the store.
#[derive(Debug, Clone)]
pub(crate) struct TaskRef {
    pub task_id: String,
}

/// Continuation target embedded in a [`truncate_result_with`] notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContinuationRef<'a> {
    Subagent(&'a str),
    BgShell(&'a str),
}

/// One frame from a background subagent: a UI event or its final result.
#[derive(Debug, Clone)]
pub(crate) enum Incoming {
    Event(SessionEvent),
    Done(BackgroundDone),
}

/// Cap a subagent's final result at `limit` chars for the parent transcript
/// (shared by the background notification and the inline tool result; the
/// stored task keeps the full text). Char-boundary safe; `limit == 0`
/// disables the cap. A truncated result ends with a notice naming the kept
/// and total char counts; when `pointer` names a persisted task, the notice
/// also carries the `task_result` continuation (the offset is the 1-based
/// line number of the first line after the kept head, `read`-aligned so a
/// mid-line cut re-reads that line — at most one line of overlap).
///
/// Idempotent: a body that already ends with a truncation notice (the body
/// pre-caps itself once, at the single point where persistence is known) is
/// returned unchanged, so a second cap at the same limit cannot clip the
/// pointer or misreport the total. The guard is STRICT: the last line must
/// parse exactly as this function's own notice (`[truncated: first N of M
/// chars]`, optionally with the `; ...` continuation) AND its kept length
/// `N` must satisfy the CURRENT limit (`N <= limit`) -- a real result that
/// merely ends with a look-alike line, or a body pre-capped under a larger
/// limit than the one in force now, is capped again.
pub(crate) fn truncate_result(text: &str, limit: usize, pointer: Option<&TaskRef>) -> String {
    truncate_result_with(
        text,
        limit,
        pointer.map(|r| ContinuationRef::Subagent(r.task_id.as_str())),
    )
}

/// Shared char-boundary cap for both subagent and background shell deliveries.
/// Keeps `recorded_truncation` idempotency and 1-based line-aligned offsets.
pub(crate) fn truncate_result_with(
    text: &str,
    limit: usize,
    pointer: Option<ContinuationRef<'_>>,
) -> String {
    if let Some(first) = text.lines().next_back().and_then(recorded_truncation) {
        if first <= limit {
            return text.to_string();
        }
    }
    let total = text.chars().count();
    if limit == 0 || total <= limit {
        return text.to_string();
    }
    let head: String = text.chars().take(limit).collect();
    let notice = match pointer {
        None => format!("\n[truncated: first {limit} of {total} chars]"),
        Some(ContinuationRef::Subagent(task_id)) => {
            let next_line = head.matches('\n').count() + 1;
            format!(
                "\n[truncated: first {limit} of {total} chars; full result is stored — \
                 continue with task_result(task_id=\"{task_id}\", offset={next_line})]"
            )
        }
        Some(ContinuationRef::BgShell(bg_id)) => {
            let next_line = head.matches('\n').count() + 1;
            format!(
                "\n[truncated: first {limit} of {total} chars; full output is stored — \
                 continue with bg(action=\"read\", id=\"{bg_id}\", offset={next_line})]"
            )
        }
    };
    format!("{head}{notice}")
}

/// Parse a line as the exact tail notice [`truncate_result`] appends --
/// `[truncated: first N of M chars]` or the same with the `; ...`
/// continuation before the closing bracket -- and return the recorded kept
/// length `N`. Anything else (a look-alike with different wording, a
/// non-numeric count, text outside the bracket) is `None`, so it never
/// passes for "already truncated".
fn recorded_truncation(line: &str) -> Option<usize> {
    let rest = line.strip_prefix("[truncated: first ")?;
    let (first, rest) = rest.split_once(" of ")?;
    let (total, rest) = rest.split_once(" chars")?;
    let continuation = rest.strip_suffix(']')?;
    if !(continuation.is_empty() || continuation.starts_with("; ")) {
        return None;
    }
    let first = first.parse::<usize>().ok()?;
    total.parse::<usize>().ok()?;
    Some(first)
}

/// Where a subagent reports its frames: the parent's borrowed [`Sink`] for a
/// foreground child, [`ChannelSink`] for a detached one.
pub(crate) trait SubagentSink: Send + Sync {
    fn emit(&self, ev: SessionEvent);
}

impl SubagentSink for Sink<'_> {
    /// Best-effort, same contract as the runner's `emit`: a poisoned mutex
    /// (only possible on panic inside the closure) drops the frame.
    fn emit(&self, ev: SessionEvent) {
        if let Ok(mut g) = self.lock() {
            (**g)(ev);
        } else {
            tracing::warn!(event = ?ev, "background: sink mutex poisoned, event dropped");
        }
    }
}

/// Frames that may be shed under backpressure: stream fragments and
/// lifecycle hints whose absence costs only a momentary display gap. Every
/// other frame (tool boundaries, subagent end, `Done`, `Error`) is structural
/// and is only dropped with a warning. A nested `SubagentChild` frame (a
/// grandchild reporting through a detached child) is graded by its PAYLOAD:
/// a wrapped delta is as droppable as a top-level one, a wrapped tool
/// boundary as structural -- grading the wrapper alone would flood the log
/// with structural-drop warnings over stream fragments.
fn is_droppable(ev: &SessionEvent) -> bool {
    match ev {
        SessionEvent::SubagentChild { ev, .. } => is_droppable(ev),
        SessionEvent::TextDelta(_)
        | SessionEvent::ReasoningDelta(_)
        | SessionEvent::CompactionDelta(_)
        | SessionEvent::LlmUsage { .. }
        | SessionEvent::Status(_)
        | SessionEvent::LlmRoundStart { .. }
        | SessionEvent::LlmRoundEnd => true,
        // Structural lifecycle frames for session-scoped background shells
        // are never droppable under backpressure (including when nested inside
        // a detached `build` subagent's `SubagentChild` stream).
        SessionEvent::BgShellStart { .. } | SessionEvent::BgShellEnd { .. } => false,
        _ => false,
    }
}

/// [`SubagentSink`] for detached tasks: pushes into the hub's channel without
/// blocking, so a background task never stalls on UI backpressure.
///
/// Also carries the terminal-frame bookkeeping: `terminal_enqueued` records
/// whether a `SubagentEnd` went through this sink successfully (see
/// [`ChannelSink::missing_terminal_frame`]).
#[derive(Clone)]
pub(crate) struct ChannelSink {
    tx: mpsc::Sender<Incoming>,
    /// Set once a `SubagentEnd` was accepted by the channel. Shared by every
    /// clone of the sink (the supervisor, the child body and the force-cancel
    /// fallback all report through the same instance).
    terminal_enqueued: Arc<AtomicBool>,
}

impl ChannelSink {
    pub(crate) fn new(tx: mpsc::Sender<Incoming>) -> Self {
        Self {
            tx,
            terminal_enqueued: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Whether a terminal `SubagentEnd` was already enqueued through this
    /// sink (any id: a detached task only ever emits its own terminal frame).
    pub(crate) fn terminal_enqueued(&self) -> bool {
        self.terminal_enqueued.load(Ordering::SeqCst)
    }

    /// The terminal frame the detached task owes the parent when its own
    /// `SubagentEnd` was shed under backpressure, or `None` when one was
    /// already enqueued. The task queues it before `Done`, so the UI never
    /// sees a result for a row that is still marked running.
    pub(crate) fn missing_terminal_frame(
        &self,
        call_id: &str,
        output: &ToolOutput,
    ) -> Option<SessionEvent> {
        if self.terminal_enqueued() {
            None
        } else {
            Some(synthesized_terminal_frame(call_id, output))
        }
    }

    /// Synthesize a fallback `BgShellEnd` frame when a background shell's own
    /// terminal frame was dropped under channel saturation.
    pub(crate) fn missing_bg_shell_terminal_frame(
        &self,
        bg_id: &str,
        ok: bool,
        cancelled: bool,
        exit_code: Option<i32>,
        summary: &str,
        completed_at_ms: i64,
    ) -> Option<SessionEvent> {
        if self.terminal_enqueued() {
            None
        } else {
            Some(synthesized_bg_shell_terminal_frame(
                bg_id,
                ok,
                cancelled,
                exit_code,
                summary,
                completed_at_ms,
            ))
        }
    }
}

/// Neutral summary of a synthesized terminal frame, worded like the child
/// body's own exit branches (`"cancelled"` / `"(cancelled)"` on cancel paths,
/// a preview on success): `"finished"` for a result, `"failed"` for an error.
pub(crate) fn terminal_summary(output: &ToolOutput) -> &'static str {
    if output.is_error {
        "failed"
    } else {
        "finished"
    }
}

/// Rebuild the terminal frame a saturated channel dropped, from the result
/// the task is about to deliver: `ok` mirrors the output, `cancelled` is
/// `false` because the lost frame's cancel state is not recoverable here (the
/// result text carries the reason for the model), and the summary is a short
/// neutral label. A liveness guarantee for the UI, not a replay.
pub(crate) fn synthesized_terminal_frame(call_id: &str, output: &ToolOutput) -> SessionEvent {
    SessionEvent::SubagentEnd {
        id: call_id.to_string(),
        ok: !output.is_error,
        cancelled: false,
        summary: terminal_summary(output).to_string(),
    }
}

/// Rebuild a missing `BgShellEnd` terminal frame when the bounded channel
/// shed the original exit event, preserving the UI liveness guarantee.
pub(crate) fn synthesized_bg_shell_terminal_frame(
    bg_id: &str,
    ok: bool,
    cancelled: bool,
    exit_code: Option<i32>,
    summary: &str,
    completed_at_ms: i64,
) -> SessionEvent {
    let summary = if summary.trim().is_empty() {
        if cancelled {
            "cancelled".to_string()
        } else if ok {
            "finished".to_string()
        } else {
            "failed".to_string()
        }
    } else {
        summary.to_string()
    };
    SessionEvent::BgShellEnd {
        id: bg_id.to_string(),
        ok,
        cancelled,
        exit_code,
        summary,
        completed_at_ms,
    }
}

impl SubagentSink for ChannelSink {
    fn emit(&self, ev: SessionEvent) {
        // Prefetched before the move so the drop logs can still name the frame.
        let kind = ev.sse_kind();
        let droppable = is_droppable(&ev);
        let terminal = matches!(
            ev,
            SessionEvent::SubagentEnd { .. } | SessionEvent::BgShellEnd { .. }
        );
        match self.tx.try_send(Incoming::Event(ev)) {
            Ok(()) => {
                if terminal {
                    self.terminal_enqueued.store(true, Ordering::SeqCst);
                }
            }
            Err(TrySendError::Full(_)) if droppable => {
                tracing::debug!(kind, "background: channel full, delta dropped");
            }
            Err(TrySendError::Full(_)) => {
                tracing::warn!(kind, "background: channel full, structural event dropped");
            }
            Err(TrySendError::Closed(_)) => {
                tracing::warn!(kind, "background: channel closed, event dropped");
            }
        }
    }
}

/// Per-session rendezvous between the parent run loop and its background
/// subagents. Shared as `Arc<BackgroundHub>` by the session state.
pub(crate) struct BackgroundHub {
    /// Sender of the current run. Swapped by every [`begin_run`], so a stale
    /// task from an earlier run hits a closed channel.
    tx: Mutex<mpsc::Sender<Incoming>>,
    /// `call_id`s of the background subagents spawned by the current run
    /// whose result has not been injected into the parent transcript yet.
    /// Keyed, not counted: a result is only ever delivered for a known id,
    /// so a duplicate `Done` (or one for an id already recovered from the
    /// task row) is dropped, and the parked wait can reconcile these ids
    /// against the store (`bg_recover::recover_due`).
    pending: Mutex<HashMap<String, PendingKind>>,
    /// Live background subagents keyed by `call_id`.
    cancels: Mutex<HashMap<String, CancellationToken>>,
    /// Results received but not yet injected into the parent transcript:
    /// they arrived in a tick that already injected one result (serial
    /// delivery, see the module header). FIFO, so a parked result is injected
    /// before anything that reported after it. NOT counted as delivered.
    stash: Mutex<VecDeque<BackgroundDone>>,
}

impl BackgroundHub {
    pub(crate) fn new() -> Self {
        let (tx, _) = mpsc::channel(CHANNEL_CAPACITY);
        Self {
            tx: Mutex::new(tx),
            pending: Mutex::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
            stash: Mutex::new(VecDeque::new()),
        }
    }

    /// Start a run on a fresh channel pair: the previous sender is replaced
    /// (stale background tasks fail their send), the pending counters restart
    /// from zero and the previous run's parked results are dropped. The
    /// caller owns the returned receiver for the run.
    pub(crate) fn begin_run(&self) -> mpsc::Receiver<Incoming> {
        let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
        *self.tx.lock().unwrap_or_else(|e| e.into_inner()) = tx;
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.stash.lock().unwrap_or_else(|e| e.into_inner()).clear();
        rx
    }

    /// Park a result for a later LLM round (serial delivery). The result is
    /// NOT marked delivered, so it keeps counting as pending.
    pub(crate) fn stash_done(&self, d: BackgroundDone) {
        self.stash
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(d);
    }

    /// Take the oldest parked result, if any.
    pub(crate) fn pop_stashed(&self) -> Option<BackgroundDone> {
        self.stash
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }

    /// Clone of the current run's sender, handed to each background task.
    pub(crate) fn sender(&self) -> mpsc::Sender<Incoming> {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Register a detached subagent by the `call_id` its result will name.
    pub(crate) fn spawn_started(&self, call_id: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(call_id.to_string(), PendingKind::Subagent);
    }

    /// Register a detached background shell by the `bg_id` its result will name.
    pub(crate) fn spawn_shell_started(&self, bg_id: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(bg_id.to_string(), PendingKind::Shell);
    }

    /// Retire one pending id: its result was injected into the transcript.
    /// An unknown id is a no-op (a duplicate delivery can never drive the
    /// accounting below zero).
    pub(crate) fn mark_delivered(&self, call_id: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(call_id);
    }

    /// Pending counts split by `(subagents, shells)`.
    pub(crate) fn pending_counts(&self) -> (usize, usize) {
        let guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let mut subagents = 0usize;
        let mut shells = 0usize;
        for kind in guard.values() {
            match kind {
                PendingKind::Subagent => subagents += 1,
                PendingKind::Shell => shells += 1,
            }
        }
        (subagents, shells)
    }

    /// Total background tasks (subagents + shells) awaiting delivery.
    pub(crate) fn pending_count(&self) -> usize {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending_count() > 0
    }

    /// Pending ids filtered by kind (sorted for deterministic recovery).
    pub(crate) fn pending_ids_of(&self, target: PendingKind) -> Vec<String> {
        let mut ids: Vec<String> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, kind)| **kind == target)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    #[cfg(test)]
    pub(crate) fn pending_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    /// Whether `call_id` is still awaiting delivery. The delivery paths use
    /// this to drop a `Done` that names an already-delivered (or never
    /// spawned) id instead of injecting it twice.
    pub(crate) fn is_pending(&self, call_id: &str) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(call_id)
    }

    /// Ids of the results parked in the stash. Recovery must skip them:
    /// their task row is terminal too, but they are already in hand and are
    /// injected in a round of their own (`bg_wait::deliver_pending`).
    pub(crate) fn parked_ids(&self) -> HashSet<String> {
        self.stash
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|d| d.call_id.clone())
            .collect()
    }

    pub(crate) fn register_cancel(&self, call_id: &str, token: CancellationToken) {
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(call_id.to_string(), token);
    }

    pub(crate) fn remove_cancel(&self, call_id: &str) {
        self.cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(call_id);
    }

    /// Fire every still-registered token and forget them all, and drop the
    /// results parked for this run (the run is ending: nothing will answer
    /// them). Returns whether at least one token was fired.
    pub(crate) fn cancel_pending(&self) -> bool {
        let mut cancels = self.cancels.lock().unwrap_or_else(|e| e.into_inner());
        let tokens = std::mem::take(&mut *cancels);
        for token in tokens.values() {
            token.cancel();
        }
        self.stash.lock().unwrap_or_else(|e| e.into_inner()).clear();
        !tokens.is_empty()
    }
}

/// Scope guard for one parent run: when the run ends while background
/// subagents are still live, their cancel tokens are fired.
pub(crate) struct BackgroundGuard(Arc<BackgroundHub>);

impl BackgroundGuard {
    pub(crate) fn new(hub: Arc<BackgroundHub>) -> Self {
        Self(hub)
    }
}

impl Drop for BackgroundGuard {
    fn drop(&mut self) {
        if self.0.cancel_pending() {
            tracing::warn!("run ended with live background subagents; cancel requested");
        }
    }
}

#[cfg(test)]
#[path = "bg_tests.rs"]
mod bg_tests;

#[cfg(test)]
#[path = "bg_sink_tests.rs"]
mod bg_sink_tests;

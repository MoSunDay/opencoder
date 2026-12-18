//! Delivery of background (detached) subagent results into the parent
//! transcript, and the idle wait that keeps a run alive until every detached
//! subagent has reported.
//!
//! Results ride the hub's single channel as [`Incoming::Done`], after every
//! frame the child emitted, so forwarding in channel order shows the whole
//! child stream before its result lands. Delivery is SERIAL: at most one
//! result is injected per LLM round, and each injection is immediately
//! followed by the regular compaction step. When several subagents finish in
//! one burst, the first result is injected and the rest are parked in the
//! hub's stash (still counted as pending, so the run stays alive until each
//! has really been injected); the run loop answers one result per round, and
//! the next round picks up the next one. A burst therefore never overflows
//! the context window in one hop, and the model addresses one result at a
//! time instead of a merged pile.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::Result;
use opencoder_core::{Message, ToolArc};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TryRecvError;
use tokio_util::sync::CancellationToken;

use super::bg::{truncate_result_with, BackgroundDone, BackgroundKind, ContinuationRef, Incoming};
use super::bg_recover::{recover_due, RECOVER_GRACE};
use super::compact_step::{maybe_compact, TurnGuards};
use super::drain::has_pending_queues;
use super::new_id;
use super::steer::{cancel_guard, has_pending_steers, reset_turn_cancel};
use crate::runner::SessionEvent;
use crate::SessionState;

/// How often the wait re-checks for a steer / queued input admitted while
/// the parent was parked on the background channel.
const POLL_TICK: Duration = Duration::from_millis(250);
/// Length of the task id echoed in the display header.
const ID_ECHO_CHARS: usize = 8;
/// Body of a notification whose result text is empty (see [`notification`]).
pub(super) const NO_OUTPUT_PLACEHOLDER: &str = "(no output)";

/// What the run loop does once a background wait has settled.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WaitOutcome {
    /// The parent was cancelled: buffered frames were forwarded, terminal
    /// frames emitted. Stop the run.
    Cancelled,
    /// Exactly one result was recorded into the transcript: run the model on
    /// it. Any further results that arrived in the same tick stay parked
    /// (stash / channel, still pending) for the rounds after it.
    Proceed,
    /// Nothing new for the model (an input or turn interrupt woke the wait,
    /// or the pending set drained without an injection): re-enter the idle
    /// boundary instead of an empty model turn.
    Redrain,
}

fn short_id(call_id: &str) -> String {
    call_id.chars().take(ID_ECHO_CHARS).collect()
}

/// The synthetic user message that carries one finished result into the
/// transcript. The body is what the model reads: ONLY the result text (the
/// same text an inline `task` call would have returned, capped at
/// `result_max_chars` by `truncate_result`; 0 = no cap) -- no harness
/// boilerplate, so the model treats it like any tool result and the
/// transcript stays free of reminder templates. `display` is the short
/// echo replay surfaces show for the user.
pub(super) fn notification(done: &BackgroundDone, result_max_chars: usize) -> Message {
    // A persisted result may arrive pre-truncated (the body embeds the
    // pointer at its single truncation point); re-capping is a no-op then,
    // and an unpersisted result gets the plain notice.
    let pointer = if done.persisted {
        Some(match &done.kind {
            BackgroundKind::Subagent => ContinuationRef::Subagent(&done.call_id),
            BackgroundKind::Shell { .. } => ContinuationRef::BgShell(&done.call_id),
        })
    } else {
        None
    };
    // An empty result must still reach the wire: `lower_messages` drops an
    // empty user message entirely, which would leave the request ending in an
    // assistant turn (some providers reject that with a 400). The body
    // falls back to a visible placeholder so the user turn survives.
    let body = match truncate_result_with(&done.output.content, result_max_chars, pointer) {
        s if s.is_empty() => NO_OUTPUT_PLACEHOLDER.to_string(),
        s => s,
    };
    let header = delivery_label(done);
    let mut m = Message::user_with_display(new_id(), body, Some(header), &[]);
    m.synthetic = true;
    m
}

/// The user-facing label for one finished task: the stored alias when one was
/// generated (`"<name> (<short id>)"`), the bare short id otherwise (tasks
/// launched without a store predate the alias).
fn delivery_label(done: &BackgroundDone) -> String {
    match &done.kind {
        BackgroundKind::Subagent => match done.name.as_deref() {
            Some(n) if !n.is_empty() => {
                format!(
                    "background subagent {n} ({}) finished",
                    short_id(&done.call_id)
                )
            }
            _ => format!("background subagent {} finished", short_id(&done.call_id)),
        },
        BackgroundKind::Shell {
            exit_code,
            cancelled,
            ..
        } => {
            if *cancelled {
                format!("background shell {} finished (cancelled)", done.call_id)
            } else if let Some(code) = exit_code {
                format!("background shell {} finished (exit {code})", done.call_id)
            } else {
                format!("background shell {} finished", done.call_id)
            }
        }
    }
}

pub(super) fn waiting_status(subagents: usize, shells: usize) -> String {
    match (subagents, shells) {
        (s, 0) => format!("waiting for {s} background subagent(s)"),
        (0, b) => format!("waiting for {b} background shell(s)"),
        (s, b) => format!("waiting for {s} subagent(s), {b} background shell(s)"),
    }
}

/// Record one result, announce it, and run the compaction step on the
/// transcript as it stands now (before the next result is injected).
async fn inject(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    done: &BackgroundDone,
    guards: &mut TurnGuards<'_>,
) -> Result<()> {
    let limit = session.config.subagent_result_max_chars();
    session.record(notification(done, limit)).await;
    on_event(SessionEvent::Status(delivery_label(done)));
    maybe_compact(session, registry, on_event, guards).await
}

/// Forward every frame already queued on the channel and inject AT MOST ONE
/// result (serial delivery, one per LLM round). Order: the oldest parked
/// result first (`pop_stashed`, it reported before anything still queued),
/// then the channel in order -- child events go to the parent's sink; the
/// first result is injected (announced, followed by its own compaction
/// evaluation) and every further result is parked in the stash WITHOUT being
/// counted as delivered, so the pending count keeps the run alive until it
/// is really injected. Returns once the channel is momentarily empty, with
/// the number of results injected (0 or 1).
pub(super) async fn deliver_pending(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    rx: &mut mpsc::Receiver<Incoming>,
    guards: &mut TurnGuards<'_>,
) -> Result<usize> {
    let mut injected = 0usize;
    if let Some(parked) = session.background.pop_stashed() {
        // Same duplicate guard as the channel path below: a parked result is
        // pending by construction, so a non-pending id was already injected
        // elsewhere and is dropped instead of delivered twice.
        if session.background.is_pending(&parked.call_id) {
            session.background.mark_delivered(&parked.call_id);
            inject(session, registry, on_event, &parked, guards).await?;
            injected = 1;
        }
    }
    loop {
        match rx.try_recv() {
            Ok(Incoming::Event(ev)) => on_event(ev),
            Ok(Incoming::Done(d)) => {
                // A result whose id is no longer pending was already
                // injected (or recovered from the task row): a duplicate
                // marker must not be delivered -- and especially not parked
                // -- a second time.
                if !session.background.is_pending(&d.call_id) {
                    tracing::debug!(
                        call_id = %d.call_id,
                        "background: duplicate result dropped"
                    );
                    continue;
                }
                if injected == 1 {
                    session.background.stash_done(d);
                    continue;
                }
                session.background.mark_delivered(&d.call_id);
                inject(session, registry, on_event, &d, guards).await?;
                injected = 1;
            }
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => return Ok(injected),
        }
    }
}

/// Forward the child frames still buffered on the channel; results are not
/// injected (the run is ending, nothing will answer them) but they do not
/// stop the forwarding either: a `Done` marker only means "the child's
/// stream ended", so the frames queued behind it -- of the same or a later
/// child -- still reach the sink before the channel runs dry.
fn forward_buffered_events(
    rx: &mut mpsc::Receiver<Incoming>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
) {
    loop {
        match rx.try_recv() {
            Ok(Incoming::Event(ev)) => on_event(ev),
            Ok(Incoming::Done(_)) => {}
            Err(_) => return,
        }
    }
}

fn turn_token(session: &SessionState) -> Option<CancellationToken> {
    session
        .turn_cancel
        .as_ref()
        .and_then(|t| t.lock().ok())
        .map(|g| g.clone())
}

/// Park the run until every background subagent of this run has reported.
/// Returns [`WaitOutcome::Proceed`] as soon as ONE result has been injected
/// (serial delivery: the run loop answers it now, results that reported in
/// the same tick stay parked for the following rounds -- still pending, so
/// the run comes back here), or [`WaitOutcome::Redrain`] once nothing is
/// pending and nothing was injected. Woken early by the parent's cancel
/// (frames forwarded, no injection), a turn-level interrupt, or a steer /
/// queued input admitted in the meantime (the loop top and the idle boundary
/// absorb those). A closed channel while results are still pending is
/// reported as [`WaitOutcome::Cancelled`] too: nothing can deliver them, and
/// a redrain would only spin.
pub(super) async fn wait(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    rx: &mut mpsc::Receiver<Incoming>,
    guards: &mut TurnGuards<'_>,
) -> Result<WaitOutcome> {
    wait_with_grace(session, registry, on_event, rx, guards, RECOVER_GRACE).await
}

/// [`wait`] with an explicit recovery grace window: a pending id whose task
/// row has been terminal for at least `grace` without its `Done` is rebuilt
/// from the row and injected (defense in depth against a lost marker; see
/// `bg_recover`). Tests drive it with a tiny window to avoid sleeping.
pub(super) async fn wait_with_grace(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    rx: &mut mpsc::Receiver<Incoming>,
    guards: &mut TurnGuards<'_>,
    grace: Duration,
) -> Result<WaitOutcome> {
    let mut announced = false;
    // Per-id clock for store-backed recovery (see `bg_recover::recover_due`).
    let mut terminal_seen: HashMap<String, Instant> = HashMap::new();
    loop {
        // A result picked up here counts exactly like one received below:
        // either way the transcript now ends with a notification to answer.
        if deliver_pending(session, registry, on_event, rx, guards).await? > 0 {
            return Ok(WaitOutcome::Proceed);
        }
        if !session.background.has_pending() {
            return Ok(WaitOutcome::Redrain);
        }
        if !announced {
            announced = true;
            let (subagents, shells) = session.background.pending_counts();
            on_event(SessionEvent::Status(waiting_status(subagents, shells)));
        }
        let hard = session.cancel.clone();
        let turn = turn_token(session);
        tokio::select! {
            biased;
            _ = cancel_guard(hard) => {
                forward_buffered_events(rx, on_event);
                return Ok(WaitOutcome::Cancelled);
            }
            _ = cancel_guard(turn) => {
                reset_turn_cancel(session);
                return Ok(WaitOutcome::Redrain);
            }
            frame = rx.recv() => match frame {
                Some(Incoming::Event(ev)) => on_event(ev),
                Some(Incoming::Done(d)) => {
                    // Duplicate guard: the id may already have been injected
                    // by store recovery while this marker was in flight.
                    if !session.background.is_pending(&d.call_id) {
                        tracing::debug!(
                            call_id = %d.call_id,
                            "background: duplicate result dropped"
                        );
                        continue;
                    }
                    session.background.mark_delivered(&d.call_id);
                    inject(session, registry, on_event, &d, guards).await?;
                    // Exactly one result per round: hand it to the model now.
                    // A result that lands right behind it is picked up by the
                    // next wait's delivery (or parked by the loop's pre-request
                    // delivery), never merged into this round.
                    return Ok(WaitOutcome::Proceed);
                }
                // Channel closed: defensive, the hub keeps a sender for the
                // whole run, so nothing more can ever arrive. With results
                // still pending a `Redrain` would only bounce the loop back
                // here (the idle boundary re-parks on the same pending set)
                // in a hot spin, so end the run instead: `settle_wait` emits
                // the terminal frames and the run guard cleans up.
                None if session.background.has_pending() => {
                    tracing::warn!(
                        pending = session.background.pending_count(),
                        "background: channel closed with results still pending; ending the run"
                    );
                    return Ok(WaitOutcome::Cancelled);
                }
                None => return Ok(WaitOutcome::Redrain),
            },
            _ = tokio::time::sleep(POLL_TICK) => {
                // Silent watchdog heartbeat for nested subagents (e.g. `build`
                // parked waiting for its own `/bg` shells): keeps the parent
                // `supervise.rs` idle timer alive without emitting any events.
                if let Some(tx) = &session.activity_tx {
                    let _ = tx.try_send(());
                }
                // Defense in depth: reconcile the outstanding ids against the
                // store and inject a terminal result whose `Done` never came,
                // through the same path as a live result. The id is retired
                // first, so the late duplicate (if it ever arrives) is
                // dropped above instead of being injected twice.
                if let Some(done) = recover_due(session, &mut terminal_seen, grace).await {
                    session.background.mark_delivered(&done.call_id);
                    inject(session, registry, on_event, &done, guards).await?;
                    return Ok(WaitOutcome::Proceed);
                }
                if has_pending_steers(session).await || has_pending_queues(session).await {
                    return Ok(WaitOutcome::Redrain);
                }
            }
        }
    }
}

/// Settle one background wait for a run-loop idle exit: a cancelled parent
/// emits its terminal frames here (`Done` after the queued round-boundary
/// changes, like every other exit of the loop); the other outcomes are
/// returned for the caller to act on.
pub(super) async fn settle_wait(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    rx: &mut mpsc::Receiver<Incoming>,
    guards: &mut TurnGuards<'_>,
) -> Result<WaitOutcome> {
    let out = wait(session, registry, on_event, rx, guards).await?;
    if out == WaitOutcome::Cancelled {
        super::bg_shell::cleanup_on_hard_cancel(session, rx, on_event).await;
        crate::model_switch::apply_queued_model_switches(session, on_event).await;
        on_event(SessionEvent::Status("interrupted".into()));
        on_event(SessionEvent::Done);
    }
    Ok(out)
}

#[cfg(test)]
#[path = "bg_delivery_tests.rs"]
mod bg_delivery_tests;

#[cfg(test)]
#[path = "bg_notification_tests.rs"]
mod bg_notification_tests;

#[cfg(test)]
#[path = "bg_wait_tests.rs"]
mod bg_wait_tests;

#[cfg(test)]
#[path = "bg_wait_cancel_tests.rs"]
mod bg_wait_cancel_tests;

#[cfg(test)]
#[path = "bg_wait_recover_tests.rs"]
mod bg_wait_recover_tests;

//! Store-backed recovery of background results whose `Incoming::Done` never
//! reached the parent loop.
//!
//! Every terminal path of a detached task ends in an awaited
//! `done_tx.send(Incoming::Done)` (`execute::background_dispatch`), so a
//! lost marker is not a normal outcome -- but the send is only best-effort
//! against a runtime that can drop the task (abort at shutdown, a panic in
//! the join path, a closed channel under a stale run). The hub keys its
//! pending set by `call_id` (`BackgroundHub::pending_ids`), so a parked wait
//! can reconcile that set against the store instead of trusting a bare
//! count: an id whose task row is terminal (`Completed` / `Failed` /
//! `Cancelled`) and stays without its `Done` for longer than
//! [`RECOVER_GRACE`] is rebuilt from the row and injected through the normal
//! delivery path (`bg_wait::inject`).
//!
//! Exclusions and guards:
//! - results parked in the hub's stash are skipped: their row is terminal
//!   too, but they are already in hand and are injected in a round of their
//!   own (`BackgroundHub::parked_ids`);
//! - a late `Done` for an already-recovered id finds the id no longer
//!   pending and is dropped by the delivery path, so recovery never
//!   double-injects;
//! - `is_error` follows the row STATUS, not the stored `ok` flag: the cancel
//!   SQL has no status guard and never touches `result`, so a timed-out row
//!   can be `Cancelled` while still carrying the child's self-reported text.
//!   Anything but `Completed` is delivered as an error, and a row without
//!   result text falls back to [`CANCELLED_PLACEHOLDER`].
//!
//! Boundary: on the panic path the task row is written `Cancelled` before
//! the `Done` carrying "subagent panicked: ..." is sent. Should that write be
//! slow enough to outlast the grace window, recovery delivers the neutral
//! placeholder and the panic detail is lost; the grace is sized so the
//! normal send wins this race in every non-pathological case.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use opencoder_core::ToolOutput;
use opencoder_store::{SubagentStatus, SubagentTaskRecord};

use super::bg::BackgroundDone;
use crate::SessionState;

/// How long a pending id must have had a terminal task row without its
/// `Done` before recovery rebuilds the result from the row. Long enough for
/// the normal `Done` send -- which immediately follows the terminal write --
/// to win the race.
pub(super) const RECOVER_GRACE: Duration = Duration::from_millis(1000);

/// Body of a recovered result whose row carries no text (the cancel paths
/// leave `result` untouched).
pub(super) const CANCELLED_PLACEHOLDER: &str = "(cancelled)";

/// Whether a task status is terminal: no further work or write can follow,
/// so a missing `Done` for such a row is final.
pub(super) fn is_terminal(status: &SubagentStatus) -> bool {
    matches!(
        status,
        SubagentStatus::Completed | SubagentStatus::Failed | SubagentStatus::Cancelled
    )
}

/// Rebuild the delivery payload from one terminal task row. `readback` says
/// the parent may page the stored text back with `task_result`, which gates
/// the truncation pointer exactly as it does on the live path.
pub(super) fn done_from_row(row: &SubagentTaskRecord, readback: bool) -> BackgroundDone {
    let is_error = row.status != SubagentStatus::Completed;
    let text = row
        .result
        .clone()
        .unwrap_or_else(|| CANCELLED_PLACEHOLDER.to_string());
    BackgroundDone {
        call_id: row.task_id.clone(),
        output: if is_error {
            ToolOutput::err(text)
        } else {
            ToolOutput::ok(text)
        },
        name: row.name.clone(),
        persisted: readback && row.result.is_some(),
    }
}

/// Poll the store once for a recoverable result.
///
/// `seen` carries the per-id grace clock across polls: an id counts as due
/// only after its row has been terminal for at least `grace`, so a `Done`
/// that is merely queued behind a slow store write still lands first. Ids
/// that left the pending set (or whose row is no longer terminal) are
/// pruned, so the clock never leaks. At most one result is returned per
/// poll: delivery is serial (one result per LLM round), so the caller
/// injects it and the next parked wait picks up the next one.
pub(super) async fn recover_due(
    session: &SessionState,
    seen: &mut HashMap<String, Instant>,
    grace: Duration,
) -> Option<BackgroundDone> {
    let store = session.store.clone()?;
    let hub = &session.background;
    let parked = hub.parked_ids();
    let pending: HashSet<String> = hub
        .pending_ids()
        .into_iter()
        .filter(|id| !parked.contains(id))
        .collect();
    if pending.is_empty() {
        seen.clear();
        return None;
    }
    let rows = match store.list_subagent_task_meta(&session.id).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, "background: recovery meta read failed");
            return None;
        }
    };
    let now = Instant::now();
    // Deterministic pick when several rows are due at once: oldest launch
    // first, then the id, so a burst recovers in the order it was spawned.
    let mut due: Vec<(i64, String)> = Vec::new();
    let mut terminal: HashSet<&str> = HashSet::new();
    for row in &rows {
        if !pending.contains(&row.task_id) || !is_terminal(&row.status) {
            continue;
        }
        terminal.insert(row.task_id.as_str());
        let first = *seen.entry(row.task_id.clone()).or_insert(now);
        if now.duration_since(first) >= grace {
            due.push((row.started_at, row.task_id.clone()));
        }
    }
    seen.retain(|id, _| terminal.contains(id.as_str()));
    due.sort();
    let (_, id) = due.into_iter().next()?;
    // The metadata list never reads `result`; the full row does. Re-check
    // the status so a row that moved on between the two reads is skipped.
    match store.get_subagent_task_in_parent(&session.id, &id).await {
        Ok(Some(row)) if is_terminal(&row.status) => {
            let readback = session.agent.tools.allows("task_result");
            Some(done_from_row(&row, readback))
        }
        Ok(_) => {
            seen.remove(&id);
            None
        }
        Err(e) => {
            tracing::warn!(error = %e, task_id = %id, "background: recovery row read failed");
            None
        }
    }
}

//! Deferred system-prompt token estimates for the UI loop.
//!
//! [`crate::app_helpers::sys_tokens_for`] walks agent instructions, skill
//! directories and the tool-schema set — plain FS IO (canonicalize, read_dir,
//! read_to_string). On the UI thread that stalls the flip frame on a cold or
//! contended disk, yet the value only feeds the corner `[tok cost]` chip,
//! which tolerates landing one anim tick late. So the switch/clear/mirror
//! paths REQUEST an estimate here and keep the stale chip value; the anim
//! ticker POLLS the finished estimate and backfills `sys_tokens` on arrival.
//!
//! Delivery is a shared result cell: [`request`] returns it so callers can
//! pick up a warm-cache result on the same frame (peek is non-destructive and
//! idempotent), while [`poll`] serves the ticker from the newest pending
//! request. Entries are keyed by agent name: a re-request for the same name
//! replaces that entry (newest computation wins), and [`poll_named`] lets a
//! test-facing waiter collect its own target's value without a concurrent
//! request for another name masking it.

use std::path::Path;
use std::sync::{Arc, Mutex};

/// Shared landing cell for one background estimate: `None` while the
/// blocking-pool computation is still running, `Some(value)` once it landed.
/// Reads are non-destructive — the same value may be picked up by the
/// requesting frame and the ticker alike.
pub(crate) type EstimateCell = Arc<Mutex<Option<u64>>>;

/// Pending requests, oldest first; the LAST entry is the newest and the only
/// one the ticker serves. Bounded: a burst of requests past [`MAX_PENDING`]
/// drops the oldest stale estimates.
static PENDING: Mutex<Vec<(String, EstimateCell)>> = Mutex::new(Vec::new());

const MAX_PENDING: usize = 16;

/// Spawn the estimate for `agent_name` (+ optional skill body) on the
/// blocking pool, register it as the newest pending request under its name
/// and return the landing cell.
pub(crate) fn request(agent_name: &str, workdir: &Path, skill: Option<&str>) -> EstimateCell {
    let cell: EstimateCell = Arc::new(Mutex::new(None));
    let name = agent_name.to_string();
    let workdir = workdir.to_path_buf();
    let skill = skill.map(str::to_string);
    let writer = Arc::clone(&cell);
    tokio::task::spawn_blocking(move || {
        let value = crate::app_helpers::sys_tokens_for(&name, &workdir, skill.as_deref());
        *writer.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
    });
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    pending.retain(|(tag, _)| *tag != agent_name);
    pending.push((agent_name.to_string(), Arc::clone(&cell)));
    while pending.len() > MAX_PENDING {
        pending.remove(0);
    }
    cell
}

/// Non-destructive read of a landing cell (see the type docs).
pub(crate) fn peek(cell: &EstimateCell) -> Option<u64> {
    *cell.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ticker side: take the finished value of the NEWEST pending request. Not
/// ready or empty slots yield `None`; the delivered slot (and any older stale
/// entries behind it) is cleared, so a later tick does not re-deliver.
pub(crate) fn poll() -> Option<u64> {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let (_, cell) = pending.pop()?;
    match peek(&cell) {
        Some(value) => {
            pending.clear();
            Some(value)
        }
        // Still computing: re-arm the slot for the next tick.
        None => {
            pending.push(cell_placeholder(&cell));
            None
        }
    }
}

/// Named wait (tests): collect the finished value of the newest request for
/// exactly `agent_name`, whatever other names are pending around it.
#[cfg(test)]
pub(crate) fn poll_named(agent_name: &str) -> Option<u64> {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let index = pending.iter().rposition(|(tag, _)| tag == agent_name)?;
    if let Some(value) = peek(&pending[index].1) {
        pending.remove(index);
        return Some(value);
    }
    None
}

/// Ticker-side backfill: overwrite `*slot` with the newest finished estimate.
/// Returns true when a value landed, so the caller can mark the frame dirty.
pub(crate) fn apply(slot: &mut u64) -> bool {
    match poll() {
        Some(value) => {
            *slot = value;
            true
        }
        None => false,
    }
}

/// Re-append an unfinished newest entry after an unready poll. (Helper keeps
/// the borrow of `pending` local to [`poll`].)
fn cell_placeholder(cell: &EstimateCell) -> (String, EstimateCell) {
    // The tag is irrelevant here: the entry stays last, so `poll` keeps
    // serving it until it lands, and `poll_named` matches by its own tag.
    (String::new(), Arc::clone(cell))
}

/// Tags pending in the shared slot, oldest first (tests): names the request
/// a path registered BEFORE its value lands — [`poll_named`] answers only
/// once the computation finished, so a not-yet-landed entry would read as
/// "never requested" either way. Read-only; hold [`test_slot_guard`] around
/// the request and this read.
#[cfg(test)]
pub(crate) fn pending_tags() -> Vec<String> {
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(tag, _)| tag.clone())
        .collect()
}

/// Serializes tests that observe the shared pending slot's shape (emptiness,
/// ordering): `request` registers unconditionally, so concurrent slot-shape
/// assertions would race. Waiters that match by name (`poll_named`) need no
/// guard — same-name interleaves carry identical values and other names
/// never mask them.
#[cfg(test)]
pub(crate) fn test_slot_guard() -> &'static tokio::sync::Mutex<()> {
    static GUARD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    &GUARD
}

#[cfg(test)]
#[path = "sys_tokens_bg_tests.rs"]
mod tests;

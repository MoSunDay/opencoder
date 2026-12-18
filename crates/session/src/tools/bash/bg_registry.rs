//! Session-scoped live registry for detached background shells.
//!
//! Every entry is keyed strictly by `(session_id, bg_id)` so one session can
//! never list, read, or stop another session's background shells.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use tokio_util::sync::CancellationToken;

/// Hard cap on concurrently running session-scoped background shells per host.
pub(super) const MAX_ACTIVE_BG_SHELLS: usize = 32;

/// Lifecycle state of a session-scoped background shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgShellStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl BgShellStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            BgShellStatus::Running => "running",
            BgShellStatus::Completed => "completed",
            BgShellStatus::Failed => "failed",
            BgShellStatus::Cancelled => "cancelled",
        }
    }

    pub fn is_terminal(self) -> bool {
        !matches!(self, BgShellStatus::Running)
    }
}

/// Public snapshot of one session-scoped background shell.
#[derive(Debug, Clone)]
pub struct BgShellSnapshot {
    pub bg_id: String,
    pub session_id: String,
    pub command: String,
    pub workdir: PathBuf,
    pub pid: u32,
    pub output_path: PathBuf,
    pub status: BgShellStatus,
    pub exit_code: Option<i32>,
    pub started_at_ms: i64,
    pub completed_at_ms: Option<i64>,
    pub output_bytes: u64,
}

/// Result of attempting to stop one background shell in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    Stopped,
    AlreadyFinished(BgShellStatus),
    NotFound,
}

pub(super) struct BgShellEntry {
    pub bg_id: String,
    pub session_id: String,
    pub command: String,
    pub workdir: PathBuf,
    pub pid: u32,
    pub output_path: PathBuf,
    pub started_at_ms: i64,
    pub cancel: CancellationToken,
    pub state: Mutex<BgShellMutable>,
}

pub(super) struct BgShellMutable {
    pub status: BgShellStatus,
    pub exit_code: Option<i32>,
    pub completed_at_ms: Option<i64>,
    pub output_bytes: u64,
}

impl BgShellEntry {
    pub(super) fn snapshot(&self) -> BgShellSnapshot {
        let st = self.state.lock().unwrap();
        let output_bytes = std::fs::metadata(&self.output_path)
            .map(|m| m.len())
            .unwrap_or(st.output_bytes);
        BgShellSnapshot {
            bg_id: self.bg_id.clone(),
            session_id: self.session_id.clone(),
            command: self.command.clone(),
            workdir: self.workdir.clone(),
            pid: self.pid,
            output_path: self.output_path.clone(),
            status: st.status,
            exit_code: st.exit_code,
            started_at_ms: self.started_at_ms,
            completed_at_ms: st.completed_at_ms,
            output_bytes,
        }
    }
}

type BgShellMap = HashMap<(String, String), Arc<BgShellEntry>>;

pub(super) fn store() -> &'static Mutex<BgShellMap> {
    static STORE: OnceLock<Mutex<BgShellMap>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn active_running_count() -> usize {
    store()
        .lock()
        .unwrap()
        .values()
        .filter(|e| e.state.lock().unwrap().status == BgShellStatus::Running)
        .count()
}

pub(super) fn generate_bg_id(session_id: &str) -> String {
    let map = store().lock().unwrap();
    for _ in 0..8 {
        let ulid = ulid::Ulid::new().to_string();
        let tail: String = ulid
            .chars()
            .rev()
            .take(8)
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
            .to_ascii_lowercase();
        let candidate = format!("bg-{tail}");
        if !map.contains_key(&(session_id.to_string(), candidate.clone())) {
            return candidate;
        }
    }
    format!("bg-{}", ulid::Ulid::new().to_string().to_ascii_lowercase())
}

/// Snapshot all background shells belonging to `session_id` (newest first).
pub fn list_for_session(session_id: &str) -> Vec<BgShellSnapshot> {
    let entries: Vec<Arc<BgShellEntry>> = store()
        .lock()
        .unwrap()
        .iter()
        .filter(|((sid, _), _)| sid == session_id)
        .map(|(_, e)| Arc::clone(e))
        .collect();
    let mut snaps: Vec<BgShellSnapshot> = entries.iter().map(|e| e.snapshot()).collect();
    snaps.sort_by(|a, b| {
        b.started_at_ms
            .cmp(&a.started_at_ms)
            .then_with(|| a.bg_id.cmp(&b.bg_id))
    });
    snaps
}

/// Lookup one background shell scoped strictly to `(session_id, bg_id)`.
pub fn get_for_session(session_id: &str, bg_id: &str) -> Option<BgShellSnapshot> {
    let entry = store()
        .lock()
        .unwrap()
        .get(&(session_id.to_string(), bg_id.to_string()))
        .cloned()?;
    Some(entry.snapshot())
}

/// Stop one running background shell scoped strictly to `(session_id, bg_id)`.
pub fn stop_for_session(session_id: &str, bg_id: &str) -> StopOutcome {
    let Some(entry) = store()
        .lock()
        .unwrap()
        .get(&(session_id.to_string(), bg_id.to_string()))
        .cloned()
    else {
        return StopOutcome::NotFound;
    };
    let status = entry.state.lock().unwrap().status;
    if status.is_terminal() {
        return StopOutcome::AlreadyFinished(status);
    }
    entry.cancel.cancel();
    StopOutcome::Stopped
}

/// Stop every currently running background shell belonging to `session_id`.
pub fn stop_all_for_session(session_id: &str) -> usize {
    let entries: Vec<Arc<BgShellEntry>> = store()
        .lock()
        .unwrap()
        .iter()
        .filter(|((sid, _), _)| sid == session_id)
        .map(|(_, e)| Arc::clone(e))
        .collect();
    let mut stopped = 0;
    for entry in entries {
        if !entry.state.lock().unwrap().status.is_terminal() {
            entry.cancel.cancel();
            stopped += 1;
        }
    }
    stopped
}

/// Remove entries and temp output files belonging to `session_id` (test/cleanup helper).
pub fn clear_for_session(session_id: &str) {
    let removed: Vec<Arc<BgShellEntry>> = {
        let mut map = store().lock().unwrap();
        let keys: Vec<(String, String)> = map
            .keys()
            .filter(|(sid, _)| sid == session_id)
            .cloned()
            .collect();
        keys.into_iter().filter_map(|k| map.remove(&k)).collect()
    };
    for entry in removed {
        entry.cancel.cancel();
        let _ = std::fs::remove_file(&entry.output_path);
    }
}

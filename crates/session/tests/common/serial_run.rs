//! Run-level harness shared by the burst-based delivery suites
//! (`serial_delivery.rs`, `task_inline_default.rs`): a session wired to a
//! `Burst` mock, a bounded `run_with_registry` that records every event, and
//! the end-of-run invariants every two-child burst case must hold.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::{ToolArc, resolve_agent};
use opencoder_llm::ChatStream;
use opencoder_session::{SessionEvent, SessionState, run_with_registry};
use opencoder_store::{Store, SubagentStatus};
use tokio_util::sync::CancellationToken;

use super::background::config;
use super::burst::{Burst, child_result};

/// Upper bound for one run; a wedged delivery path fails fast instead of
/// hanging the suite.
const RUN_BUDGET: Duration = Duration::from_secs(30);

/// A session named `name`, wired to the in-memory `store` and the `Burst`
/// mock, with its own cancel token.
pub fn session_for(name: &str, store: Arc<dyn Store>, mock: Arc<Burst>) -> SessionState {
    SessionState::new(
        name,
        resolve_agent("act").unwrap(),
        config(),
        mock as Arc<dyn ChatStream>,
        std::env::temp_dir(),
    )
    .with_store(store)
    .with_cancel(CancellationToken::new())
}

/// Run `session` on "go" with `registry`, recording every event, within
/// [`RUN_BUDGET`]; both the timeout and a run error fail the test.
pub async fn run(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    events: &Arc<Mutex<Vec<SessionEvent>>>,
) {
    let events_for_run = events.clone();
    let result = tokio::time::timeout(
        RUN_BUDGET,
        run_with_registry(session, "go".into(), Vec::new(), registry, move |ev| {
            events_for_run.lock().unwrap().push(ev)
        }),
    )
    .await;
    assert!(result.is_ok(), "run did not finish within the budget");
    assert!(result.unwrap().is_ok(), "run returned an error");
}

/// What every burst case must hold at the end: one top-level `Done`, last;
/// both children finished ok with their result in the terminal frame; both
/// task rows completed.
pub fn assert_clean_finish(events: &[SessionEvent], tasks: &[opencoder_store::SubagentTaskRecord]) {
    let dones = events
        .iter()
        .filter(|ev| matches!(ev, SessionEvent::Done))
        .count();
    assert_eq!(dones, 1, "exactly one top-level Done");
    assert!(
        matches!(events.last(), Some(SessionEvent::Done)),
        "Done is the last frame, got {:?}",
        events.last()
    );
    let ends: Vec<(bool, String)> = events
        .iter()
        .filter_map(|ev| match ev {
            SessionEvent::SubagentEnd { ok, summary, .. } => Some((*ok, summary.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(ends.len(), 2, "two terminal frames, got {ends:?}");
    assert!(ends.iter().all(|(ok, _)| *ok), "both children ok: {ends:?}");
    for job in ["A", "B"] {
        assert!(
            ends.iter().any(|(_, s)| s.contains(&child_result(job))),
            "the terminal frame of job {job} carries its result: {ends:?}"
        );
    }
    assert_eq!(tasks.len(), 2, "two task rows");
    assert!(
        tasks
            .iter()
            .all(|t| matches!(t.status, SubagentStatus::Completed)),
        "both tasks completed: {:?}",
        tasks.iter().map(|t| &t.status).collect::<Vec<_>>()
    );
}

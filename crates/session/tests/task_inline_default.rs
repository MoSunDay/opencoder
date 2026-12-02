//! The `task` routing default at the run level: a `task` call whose
//! `background` flag is unset -- or explicitly `false` -- runs INLINE, even
//! when batched with other `task` calls. The batch is awaited like any tool
//! batch: every child runs to completion inside it, each call's tool result
//! is its child's result, nothing is detached (no acknowledgement, no
//! notification, no background wait) and the run continues only once the
//! whole batch reported. Only an explicit `background: true` detaches.
//!
//! The flag table and the dispatch signatures are pinned at the unit level
//! in `runner::execute_tests`; the detached delivery mechanics (serial
//! one-per-round, stash, truncation) in `serial_delivery.rs`.

mod common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use common::background::text_done;
use common::burst::*;
use common::serial_run::{assert_clean_finish, run, session_for};
use opencoder_llm::LlmEvent;
use opencoder_session::SessionEvent;
use opencoder_store::{Store, TursoStore};

/// Parent script: ONE turn with two `task` calls carrying `background`
/// verbatim (`None` leaves the key out, as a model that never mentions the
/// flag would), then a plain text answer.
fn two_batched_tasks(flag: Option<bool>) -> ParentScript {
    // A plain `fn` pointer per flag value (the `Burst` mock scripts by
    // pointer); the shared body below keeps the three in step.
    fn turn(flag: Option<bool>, n: usize) -> Vec<LlmEvent> {
        match n {
            0 => vec![batch(vec![
                task_call("task-A", "A", flag),
                task_call("task-B", "B", flag),
            ])],
            _ => vec![text_done("parent: final answer")],
        }
    }
    match flag {
        None => |n| turn(None, n),
        Some(false) => |n| turn(Some(false), n),
        Some(true) => |n| turn(Some(true), n),
    }
}

/// Both children ran inline inside the batch: the parent's second round
/// already carries both results as the batch's tool results (so the parent
/// never parked on a background wait and no notification was injected), the
/// children's lifecycle frames are complete and the run finished cleanly.
async fn assert_ran_inline(
    store: &Arc<dyn Store>,
    mock: &Arc<Burst>,
    session_id: &str,
    events: &[SessionEvent],
) {
    let parent = parent_requests(&mock.snapshot_requests());
    assert_eq!(
        mock.parent_calls.load(Ordering::SeqCst),
        2,
        "parent rounds: dispatch (children awaited), final answer"
    );
    assert_eq!(
        mock.child_calls.load(Ordering::SeqCst),
        2,
        "one model turn per child"
    );

    let after_batch = full_text(&parent[1]);
    for job in ["A", "B"] {
        assert!(
            after_batch.contains(&child_result(job)),
            "the batch's tool results carry job {job}: {after_batch}"
        );
    }
    assert!(
        !after_batch.contains("started in the background"),
        "nothing was detached: {after_batch}"
    );
    assert_eq!(
        notification_counts(&parent),
        vec![0, 0],
        "an inline batch injects no notification"
    );
    let statuses: Vec<String> = events
        .iter()
        .filter_map(|ev| match ev {
            SessionEvent::Status(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert!(
        !statuses.iter().any(|s| s.starts_with("waiting for")),
        "the run never parks on a background wait: {statuses:?}"
    );

    let (starts, ends) = lifecycle_positions(events);
    assert_eq!(starts.len(), 2, "two SubagentStart frames");
    assert_eq!(ends.len(), 2, "two SubagentEnd frames");
    let tasks = store.list_subagent_tasks(session_id).await.unwrap();
    assert_clean_finish(events, &tasks);
}

/// Run the two-call batch scripted by `parent` to completion and hand back
/// the store, the mock, the session id and the recorded events.
async fn run_two_batched_tasks(
    parent: ParentScript,
    name: &str,
) -> (Arc<dyn Store>, Arc<Burst>, String, Vec<SessionEvent>) {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    // Children run freely: nothing is detached, so nothing needs a gate.
    let mock = Arc::new(Burst::new(parent, 2));
    let registry = opencoder_session::tools::registry();
    let mut session = session_for(name, store.clone(), mock.clone());
    let session_id = session.id.clone();
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    run(&mut session, &registry, &events).await;
    let events = events.lock().unwrap().clone();
    (store, mock, session_id, events)
}

/// Two `task` calls with NO `background` field in one batch: the batch size
/// does not change the routing -- both stay inline.
#[tokio::test]
async fn batched_task_calls_stay_inline_by_default() {
    let (store, mock, session_id, events) =
        run_two_batched_tasks(two_batched_tasks(None), "inline-default").await;
    assert_ran_inline(&store, &mock, &session_id, &events).await;
}

/// Two `task` calls explicitly marked `background: false` in one batch:
/// inline, exactly like the unset case.
#[tokio::test]
async fn batched_task_calls_with_explicit_false_stay_inline() {
    let (store, mock, session_id, events) =
        run_two_batched_tasks(two_batched_tasks(Some(false)), "inline-explicit-false").await;
    assert_ran_inline(&store, &mock, &session_id, &events).await;
}

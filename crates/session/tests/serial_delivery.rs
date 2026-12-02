//! Serial delivery of background (detached) subagent results: ONE result per
//! LLM round, the rest parked until a round of their own.
//!
//! 1. two explicit `background: true` children that report together while
//!    the parent is parked on the background wait are answered one per
//!    round: the parent's requests carry 0, 0, 1, then 2 notifications --
//!    never both results in one hop;
//! 2. a burst that lands while the parent is blocked in a tool call is
//!    delivered the same way through the pre-request delivery: the first
//!    result is injected, the second parked in the hub's stash and injected
//!    by the very next round.
//!
//! The inline default (`background` unset / `false` stays inline even
//! batched) is covered at the run level by `task_inline_default.rs`; both
//! files share the burst run harness `common::serial_run`. The
//! single-child delivery contract lives in `background_subagent_delivery.rs`;
//! all share `common::background`, the burst mock is `common::burst`.

mod common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::background::{text_done, wait_until};
use common::burst::*;
use common::serial_run::{assert_clean_finish, run, session_for};
use opencoder_llm::{CompletedToolCall, LlmEvent};
use opencoder_session::SessionEvent;
use opencoder_store::{Store, SubagentStatus, TursoStore};
use serde_json::json;
use tokio::sync::Notify;

/// Parent script (cases 1-2): one turn with two explicit background `task`
/// calls (case 2 adds a blocking tool call to the batch), then plain text
/// answers.
fn two_background_tasks_then_hold(n: usize) -> Vec<LlmEvent> {
    match n {
        0 => vec![batch(vec![
            task_call("task-A", "A", Some(true)),
            task_call("task-B", "B", Some(true)),
            CompletedToolCall {
                id: "hold-1".into(),
                name: "hold".into(),
                input: json!({}),
            },
        ])],
        _ => vec![text_done("parent: final answer")],
    }
}

fn two_background_tasks(n: usize) -> Vec<LlmEvent> {
    match n {
        0 => vec![batch(vec![
            task_call("task-A", "A", Some(true)),
            task_call("task-B", "B", Some(true)),
        ])],
        _ => vec![text_done("parent: moving on")],
    }
}

/// The i-th parent request carries exactly the given results (and the
/// others not yet), i.e. one new notification per round.
fn assert_carries(parent: &[opencoder_llm::ChatRequest], i: usize, jobs: &[&str]) {
    let text = full_text(&parent[i]);
    for job in ["A", "B"] {
        let expected = jobs.contains(&job);
        assert_eq!(
            text.contains(&child_result(job)),
            expected,
            "request {i} must carry {jobs:?}: {text}"
        );
    }
}

/// Case 1: two explicit background children that report together while the
/// parent is parked on the background wait are answered one per round.
#[tokio::test]
async fn results_reporting_together_at_the_wait_are_answered_one_per_round() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(Burst::new(two_background_tasks, 0));
    let registry = opencoder_session::tools::registry();
    let mut session = session_for("serial-batched", store.clone(), mock.clone());
    let session_id = session.id.clone();
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));

    // Open the children's gate only once the parent is parked on the
    // background wait AND both children started their model turn: the two
    // results then land together, behind the request the parent already
    // made, and have to be answered one at a time.
    let releaser = tokio::spawn({
        let events = events.clone();
        let mock = mock.clone();
        async move {
            wait_until(|| {
                let parked = events.lock().unwrap().iter().any(|ev| {
                    matches!(ev, SessionEvent::Status(s) if s.starts_with("waiting for 2 background"))
                });
                parked && mock.child_calls.load(Ordering::SeqCst) == 2
            })
            .await;
            mock.gate.add_permits(2);
        }
    });
    run(&mut session, &registry, &events).await;
    releaser.await.unwrap();

    let events = events.lock().unwrap().clone();
    let parent = parent_requests(&mock.snapshot_requests());
    assert_eq!(
        mock.parent_calls.load(Ordering::SeqCst),
        4,
        "parent rounds: dispatch, continue, answer one result, answer the other"
    );
    assert_eq!(
        mock.child_calls.load(Ordering::SeqCst),
        2,
        "one model turn per child"
    );

    // 1. Explicit `background: true`: both detached at once.
    let continued = full_text(&parent[1]);
    assert_eq!(
        continued.matches("started in the background").count(),
        2,
        "both task results announce the detached run: {continued}"
    );

    // 2. Serial delivery: one new notification per round.
    assert_eq!(
        notification_counts(&parent),
        vec![0, 0, 1, 2],
        "notifications per parent round"
    );
    let third = full_text(&parent[2]);
    let first_job = if third.contains(&child_result("A")) {
        "A"
    } else {
        "B"
    };
    assert_carries(&parent, 2, &[first_job]);
    assert_carries(&parent, 3, &["A", "B"]);

    // 3. Concurrency held: both children started before either finished.
    let (starts, ends) = lifecycle_positions(&events);
    assert_eq!(starts.len(), 2, "two SubagentStart frames");
    assert_eq!(ends.len(), 2, "two SubagentEnd frames");
    assert!(
        starts[1] < ends[0],
        "second SubagentStart precedes the first SubagentEnd: starts={starts:?} ends={ends:?}"
    );

    let tasks = store.list_subagent_tasks(&session_id).await.unwrap();
    assert_clean_finish(&events, &tasks);
}

#[tokio::test]
async fn a_burst_landing_during_a_blocking_tool_call_is_delivered_one_per_round() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    // Children run freely: their results land while the parent is held.
    let mock = Arc::new(Burst::new(two_background_tasks_then_hold, 2));
    let release = Arc::new(Notify::new());
    let registry = registry_with_hold(release.clone());
    let mut session = session_for("serial-hold", store.clone(), mock.clone());
    let session_id = session.id.clone();
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));

    // Release the parent only once both children closed their rows and had
    // a moment to hand their results to the background channel.
    let releaser = tokio::spawn({
        let store = store.clone();
        let session_id = session_id.clone();
        async move {
            loop {
                let tasks = store.list_subagent_tasks(&session_id).await.unwrap();
                if tasks.len() == 2
                    && tasks
                        .iter()
                        .all(|t| matches!(t.status, SubagentStatus::Completed))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            release.notify_one();
        }
    });
    run(&mut session, &registry, &events).await;
    releaser.await.unwrap();

    let events = events.lock().unwrap().clone();
    let parent = parent_requests(&mock.snapshot_requests());
    assert_eq!(
        mock.parent_calls.load(Ordering::SeqCst),
        3,
        "parent rounds: dispatch+hold, answer one result, answer the other"
    );
    assert_eq!(
        mock.child_calls.load(Ordering::SeqCst),
        2,
        "one model turn per child"
    );

    // The blocking call came back after both children had reported: the
    // whole burst was queued before the request was built.
    let after_hold = full_text(&parent[1]);
    assert!(after_hold.contains("hold released"), "{after_hold}");
    assert_eq!(
        after_hold.matches("started in the background").count(),
        2,
        "both task results announce the detached run: {after_hold}"
    );
    // Serial delivery through the pre-request step: one result per round.
    assert_eq!(
        notification_counts(&parent),
        vec![0, 1, 2],
        "notifications per parent round"
    );
    let second = full_text(&parent[1]);
    let first_job = if second.contains(&child_result("A")) {
        "A"
    } else {
        "B"
    };
    // The burst is forwarded in report order and the first result is
    // injected where it sits in that order: each child's terminal frame
    // precedes the announcement of its own injection, never the other way.
    let injections = injection_positions(&events);
    assert_eq!(injections.len(), 2, "one injection announcement per result");
    let other_job = if first_job == "A" { "B" } else { "A" };
    let end_of = |job: &str| end_position(&events, &format!("task-{job}")).unwrap();
    assert!(
        end_of(first_job) < injections[0],
        "the first injected child's terminal frame precedes its injection"
    );
    assert!(
        end_of(other_job) < injections[1],
        "the second child's terminal frame precedes its injection"
    );
    assert_carries(&parent, 1, &[first_job]);
    assert_carries(&parent, 2, &["A", "B"]);

    let tasks = store.list_subagent_tasks(&session_id).await.unwrap();
    assert_clean_finish(&events, &tasks);
}

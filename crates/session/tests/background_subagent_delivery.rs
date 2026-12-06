//! End-to-end contract of a detached (`"background": true`) subagent:
//!
//! 1. the `task` call returns immediately with a "started in the background"
//!    result and the parent keeps its turn;
//! 2. with nothing else to do, the run parks on the background channel
//!    ("waiting for 1 background subagent(s)") instead of emitting `Done`;
//! 3. when the child reports, its result is injected as a synthetic user
//!    message whose body is the result text alone (the display header is the
//!    only UI-facing marker) and the parent answers it in a new model turn;
//! 4. only then does the run end (`Done` last, nothing pending);
//! 5. a child cancelled from the UI, or a parent turn interrupt that leaves
//!    the child wedged, is delivered the same way: terminal frame, injected
//!    failed result, then `Done`;
//! 6. a parent turn interrupt that the child absorbs and recovers from
//!    within the grace window is delivered as a normal completion: the
//!    child's own `ok` terminal frame, injected result carrying the findings,
//!    then `Done`;
//! 7. a queued or steered input admitted while the run is parked (4) is
//!    HELD until every result was injected: the parked run consumes nothing,
//!    the injection is answered first and only then does the queued input
//!    apply at the next idle boundary.
//!
//! Cancel-path cases (5-6) live in `background_subagent_cancel.rs`; this
//! file exercises the delivery contract (1-4, 7). Several results landing in
//! one burst (one per LLM round, the rest parked) are covered by
//! `serial_delivery.rs`. All share the harness in `common::background`.

mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::background::*;
use opencoder_core::{resolve_agent, Message, Role, ToolArc};
use opencoder_llm::{ChatRequest, ChatStream};
use opencoder_session::{run_with_registry, SessionEvent, SessionState};
use opencoder_store::{Delivery, SessionInput, Store, SubagentStatus, TursoStore};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

/// Body of the synthetic notification a request carries, identified by its
/// display header (the body is the child's result text alone, so it carries
/// nothing to recognize it by).
fn notification_text(r: &ChatRequest) -> Option<String> {
    r.messages
        .iter()
        .find(|m| m.synthetic && m.display.as_deref().is_some_and(is_notification_header))
        .map(Message::text)
}

#[tokio::test]
async fn background_subagent_result_is_delivered_before_the_run_ends() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(Scripted {
        requests: Mutex::new(Vec::new()),
        parent_calls: AtomicUsize::new(0),
        child_calls: AtomicUsize::new(0),
        child_blocks_again: false,
        child_fails: false,
    });
    let release = Arc::new(Notify::new());
    let mut registry: HashMap<String, ToolArc> = opencoder_session::tools::registry();
    registry.insert(
        "gate".into(),
        Arc::new(Gate {
            release: release.clone(),
        }) as ToolArc,
    );

    let mut session = SessionState::new(
        "bg-delivery",
        resolve_agent("act").unwrap(),
        config(),
        mock.clone() as Arc<dyn ChatStream>,
        std::env::temp_dir(),
    )
    .with_store(store.clone())
    .with_cancel(CancellationToken::new());
    let session_id = session.id.clone();

    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_for_run = events.clone();
    // Release the child once the parent is parked on the background wait.
    let releaser = tokio::spawn({
        let events = events.clone();
        async move {
            loop {
                if events
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("waiting for 1 background")))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            release.notify_one();
        }
    });

    let result = tokio::time::timeout(
        Duration::from_secs(30),
        run_with_registry(
            &mut session,
            "go".into(),
            Vec::new(),
            &registry,
            move |ev| events_for_run.lock().unwrap().push(ev),
        ),
    )
    .await;
    releaser.await.unwrap();
    assert!(result.is_ok(), "run did not finish within 30s");
    assert!(result.unwrap().is_ok(), "run returned an error");

    let events = events.lock().unwrap().clone();
    let statuses = |needle: &str| find_status(&events, needle);

    // 1. The task call returned at once with the detached acknowledgement.
    let task_end = events
        .iter()
        .find_map(|ev| match ev {
            SessionEvent::ToolEnd {
                name,
                output,
                is_error,
                ..
            } if name == "task" => Some((output.clone(), *is_error)),
            _ => None,
        })
        .expect("the task tool must end");
    assert!(!task_end.1, "background dispatch is not an error");
    assert!(
        task_end.0.contains("started in the background"),
        "got {:?}",
        task_end.0
    );

    // 2. The parent parked instead of ending under the running child.
    let waiting = statuses("waiting for 1 background subagent(s)")
        .expect("the parent must announce the background wait");
    let finished = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("background subagent ") && s.ends_with(" finished")))
        .expect("the injected result must be announced");
    assert!(waiting < finished, "the wait precedes the delivery: {waiting} vs {finished}");
    let done_count = events
        .iter()
        .filter(|ev| matches!(ev, SessionEvent::Done))
        .count();
    assert_eq!(done_count, 1, "exactly one terminal frame");
    assert!(
        matches!(events.last(), Some(SessionEvent::Done)),
        "Done is the last frame, got {:?}",
        events.last()
    );
    assert!(
        !events[..finished]
            .iter()
            .any(|ev| matches!(ev, SessionEvent::Done)),
        "no Done while the child was still running"
    );

    // 3. The child's stream and result reached the parent, and the model
    //    answered the injected notification.
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            SessionEvent::SubagentChild { ev, .. }
                if matches!(&**ev, SessionEvent::TextDelta(t) if t == CHILD_FINDINGS)
        )),
        "the child's frames are forwarded to the parent's sink"
    );
    let requests = mock.requests.lock().unwrap().clone();
    assert_eq!(
        mock.parent_calls.load(Ordering::SeqCst),
        3,
        "parent turns: dispatch, continue, answer"
    );
    assert_eq!(
        mock.child_calls.load(Ordering::SeqCst),
        2,
        "child turns: gate, report"
    );
    // The parent's last request is the one carrying the notification, and
    // the notification body is the child's result text ALONE -- no harness
    // boilerplate (reminder header, task id / type / prompt / status lines)
    // around it, only the UI display header identifies it.
    let answered: Vec<&ChatRequest> = requests
        .iter()
        .filter(|r| notification_text(r).is_some())
        .collect();
    assert_eq!(
        answered.len(),
        1,
        "exactly one request carries the notification"
    );
    assert!(std::ptr::eq(answered[0], requests.last().unwrap()));
    assert_eq!(
        notification_text(answered[0]).as_deref(),
        Some(CHILD_FINDINGS),
        "the notification body is the child's result text, nothing else"
    );
    let last = session.messages.last().unwrap();
    assert_eq!(last.role, Role::Assistant);
    assert!(
        last.text().contains("final answer"),
        "got {:?}",
        last.text()
    );

    // 4. The run ended only after the task row was closed.
    let tasks = store.list_subagent_tasks(&session_id).await.unwrap();
    assert_eq!(tasks.len(), 1);
    assert!(matches!(tasks[0].status, SubagentStatus::Completed));
}

/// A queued input (here the bare mode switch `/plan`) admitted while the run
/// is parked on a detached subagent is HELD until every result was injected.
///
/// Both drain entries gate on the run's pending detached subagents: the wait
/// wakes on the poll tick that sees the queued row, the loop re-enters the
/// idle boundary and parks again WITHOUT popping it, and only the injection
/// opens the gate. Observed order, pinned below: injection announcement ->
/// the injected result is answered in the next model round (the loop top
/// never pops the queue) -> the queued switch applies at the following idle
/// boundary (`AgentSwitch`, no LLM turn for a bare command) -> a single
/// final `Done`. Before the gate the first wake popped the row and switched
/// the agent ahead of the child's findings.
#[tokio::test]
async fn queued_mode_switch_is_held_until_background_results_delivered() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(Scripted {
        requests: Mutex::new(Vec::new()),
        parent_calls: AtomicUsize::new(0),
        child_calls: AtomicUsize::new(0),
        child_blocks_again: false,
        child_fails: false,
    });
    let release = Arc::new(Notify::new());
    let mut registry: HashMap<String, ToolArc> = opencoder_session::tools::registry();
    registry.insert(
        "gate".into(),
        Arc::new(Gate {
            release: release.clone(),
        }) as ToolArc,
    );
    let mut session = SessionState::new(
        "bg-delivery-queued",
        resolve_agent("act").unwrap(),
        config(),
        mock.clone() as Arc<dyn ChatStream>,
        std::env::temp_dir(),
    )
    .with_store(store.clone())
    .with_cancel(CancellationToken::new());
    let session_id = session.id.clone();

    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_for_run = events.clone();
    // Once the parent is parked: admit a queued bare `/plan`, hold the child
    // for >= 2 poll ticks (the wait wakes on the row and re-parks), prove the
    // gate held (no switch, row still pending), then release the child.
    let firer = tokio::spawn({
        let events = events.clone();
        let store = store.clone();
        let session_id = session_id.clone();
        async move {
            wait_until(|| parked_on_background_wait(&events.lock().unwrap())).await;
            store
                .admit_input(&SessionInput {
                    seq: None,
                    id: "queue-plan".into(),
                    session_id: session_id.clone(),
                    delivery: Delivery::Queue,
                    prompt: "/plan".into(),
                    images: vec![],
                    admitted_seq: 0,
                    promoted_seq: None,
                    display_text: None,
                })
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(600)).await;
            assert!(
                !events
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|ev| matches!(ev, SessionEvent::AgentSwitch(_))),
                "the queued switch must not apply while the child is still running"
            );
            let rows = store
                .pending_inputs(&session_id, Delivery::Queue)
                .await
                .unwrap();
            assert_eq!(rows.len(), 1, "the queued row stays pending while parked");
            assert!(rows[0].promoted_seq.is_none());
            release.notify_one();
        }
    });

    let result = tokio::time::timeout(
        Duration::from_secs(30),
        run_with_registry(
            &mut session,
            "go".into(),
            Vec::new(),
            &registry,
            move |ev| events_for_run.lock().unwrap().push(ev),
        ),
    )
    .await;
    firer.await.unwrap();
    assert!(result.is_ok(), "run did not finish within 30s");
    assert!(result.unwrap().is_ok(), "run returned an error");

    let events = events.lock().unwrap().clone();
    let waiting = find_status(&events, "waiting for 1 background subagent(s)")
        .expect("the parent must announce the background wait");
    let finished = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("background subagent ") && s.ends_with(" finished")))
        .expect("the injected result must be announced");
    assert!(waiting < finished, "the wait precedes the delivery: {waiting} vs {finished}");

    // 1. The queued switch applied only AFTER the injection.
    let switches: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, ev)| matches!(ev, SessionEvent::AgentSwitch(_)))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(switches.len(), 1, "exactly one switch frame");
    assert!(
        switches[0] > finished,
        "the switch follows the injection: {} vs {finished}",
        switches[0]
    );
    assert!(matches!(&events[switches[0]], SessionEvent::AgentSwitch(a) if a == "plan"));
    assert_eq!(session.agent.name, "plan");
    assert!(
        store
            .pending_inputs(&session_id, Delivery::Queue)
            .await
            .unwrap()
            .is_empty(),
        "the queued row was consumed once the gate opened"
    );

    // 2. The injected result was answered BEFORE the switch: parent turns are
    //    dispatch, moving on, answer -- and the answer is the last request,
    //    ending with the notification body (the child's result text alone).
    let requests = mock.requests.lock().unwrap().clone();
    assert_eq!(
        mock.parent_calls.load(Ordering::SeqCst),
        3,
        "parent turns: dispatch, moving on, answer"
    );
    assert_eq!(
        mock.child_calls.load(Ordering::SeqCst),
        2,
        "child turns: gate, report"
    );
    let last = requests.last().unwrap();
    assert!(
        last.messages.last().is_some_and(|m| m.synthetic
            && m.display.as_deref().is_some_and(is_notification_header)),
        "the last request ends with the injected notification"
    );
    assert_eq!(
        notification_text(last).as_deref(),
        Some(CHILD_FINDINGS),
        "the notification body is the child's result text, nothing else"
    );
    let last = session.messages.last().unwrap();
    assert!(last.role == Role::Assistant && last.text().contains("final answer"), "got {:?}", last.text());

    // 3. A single terminal frame, only after the injection; the task row is
    //    closed.
    let dones: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, ev)| matches!(ev, SessionEvent::Done))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(dones, [events.len() - 1], "exactly one Done, the last frame");
    assert!(
        dones[0] > finished,
        "Done follows the injection: {:?} vs {finished}",
        dones
    );
    let tasks = store.list_subagent_tasks(&session_id).await.unwrap();
    assert_eq!(tasks.len(), 1);
    assert!(matches!(tasks[0].status, SubagentStatus::Completed));
}

//! A detached (`"background": true`) subagent whose provider call fails:
//! the child's task row goes `Failed` while the parent is parked on the
//! background wait, and the failure MUST still be delivered as an injected
//! result followed by a normal run end (`Done` last, nothing pending).
//!
//! Pins the contract the store-backed recovery (`runner::bg_recover`)
//! defends: a terminal task row whose `Done` marker never reaches the parent
//! loop must not park the run forever. The happy-path delivery contract
//! lives in `background_subagent_delivery.rs`, the cancel paths in
//! `background_subagent_cancel.rs`; all share `common::background`.

mod common;

use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::background::*;
use opencoder_core::resolve_agent;
use opencoder_llm::{ChatRequest, ChatStream};
use opencoder_session::{run_with_registry, SessionEvent, SessionState};
use opencoder_store::{Store, SubagentStatus, TursoStore};
use tokio_util::sync::CancellationToken;

/// Run the scripted parent with a child whose provider call fails, and
/// return `(events, transcript, task rows)`.
async fn run_with_failing_child() -> (
    Vec<SessionEvent>,
    Vec<opencoder_core::Message>,
    Vec<opencoder_store::SubagentTaskRecord>,
) {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(Scripted {
        requests: Mutex::new(Vec::new()),
        parent_calls: AtomicUsize::new(0),
        child_calls: AtomicUsize::new(0),
        child_blocks_again: false,
        child_fails: true,
    });
    let registry: HashMap<String, opencoder_core::ToolArc> = opencoder_session::tools::registry();
    let mut session = SessionState::new(
        "bg-failure",
        resolve_agent("act").unwrap(),
        config(),
        mock as Arc<dyn ChatStream>,
        std::env::temp_dir(),
    )
    .with_store(store.clone())
    .with_cancel(CancellationToken::new());
    let session_id = session.id.clone();

    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_for_run = events.clone();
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
    assert!(result.is_ok(), "run did not finish within 30s");
    assert!(result.unwrap().is_ok(), "run returned an error");

    let tasks = store.list_subagent_tasks(&session_id).await.unwrap();
    let events = events.lock().unwrap().clone();
    (events, session.messages.clone(), tasks)
}

#[tokio::test]
async fn failed_background_child_is_delivered_and_the_run_ends() {
    let (events, messages, tasks) = run_with_failing_child().await;

    // The task row reached a terminal Failed state.
    assert_eq!(tasks.len(), 1, "exactly one detached task");
    assert_eq!(tasks[0].status, SubagentStatus::Failed);
    assert_eq!(tasks[0].ok, Some(false));
    let stored = tasks[0].result.clone().expect("the failure text is stored");
    assert!(
        stored.starts_with("subagent failed:"),
        "the real failure reason is persisted, got {stored:?}"
    );

    // The parent parked on the background wait, then the failure was
    // injected (announced) and answered before the run ended.
    let waiting = find_status(&events, "waiting for 1 background subagent(s)")
        .expect("the parent must announce the background wait");
    let finished = events
        .iter()
        .position(|ev| {
            matches!(
                ev,
                SessionEvent::Status(s)
                    if s.starts_with("background subagent ") && s.ends_with(" finished")
            )
        })
        .expect("the injected failure must be announced");
    assert!(
        waiting < finished,
        "the wait precedes the delivery: {waiting} vs {finished}"
    );
    let bodies = notification_bodies(&messages);
    assert_eq!(bodies.len(), 1, "exactly one result is injected");
    assert!(
        bodies[0].starts_with("subagent failed:"),
        "the injected body is the failure text, got {:?}",
        bodies[0]
    );

    // The run ended normally: exactly one top-level `Done`, as the last
    // frame, after the injection was announced.
    assert_eq!(
        events
            .iter()
            .filter(|ev| matches!(ev, SessionEvent::Done))
            .count(),
        1,
        "exactly one terminal frame"
    );
    assert!(
        matches!(events.last(), Some(SessionEvent::Done)),
        "Done is the last frame, got {:?}",
        events.last()
    );

    // The child reported a non-ok terminal frame (the UI row clears).
    let ends = terminal_frames(&events, TASK_CALL_ID);
    assert!(
        ends.iter().any(|(ok, _, _)| !ok),
        "the child's terminal frame reports the failure: {ends:?}"
    );
}

/// The model must actually see the failure: the parent's request after the
/// injection carries the notification, so it can react to the cause instead
/// of silently ending under a failed child.
#[tokio::test]
async fn failed_background_child_reaches_the_parent_model() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(Scripted {
        requests: Mutex::new(Vec::new()),
        parent_calls: AtomicUsize::new(0),
        child_calls: AtomicUsize::new(0),
        child_blocks_again: false,
        child_fails: true,
    });
    let registry: HashMap<String, opencoder_core::ToolArc> = opencoder_session::tools::registry();
    let mut session = SessionState::new(
        "bg-failure-model",
        resolve_agent("act").unwrap(),
        config(),
        mock.clone() as Arc<dyn ChatStream>,
        std::env::temp_dir(),
    )
    .with_store(store)
    .with_cancel(CancellationToken::new());

    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_for_run = events.clone();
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
    assert!(result.is_ok(), "run did not finish within 30s");
    assert!(result.unwrap().is_ok(), "run returned an error");

    let requests = mock.requests.lock().unwrap();
    let parent_requests: Vec<&ChatRequest> = requests
        .iter()
        .filter(|r| {
            r.messages
                .iter()
                .any(|m| m.synthetic && m.display.as_deref().is_some_and(is_notification_header))
        })
        .collect();
    assert!(
        !parent_requests.is_empty(),
        "a request must carry the injected failure notification"
    );
    assert!(
        parent_requests[0]
            .messages
            .iter()
            .any(|m| m.text().starts_with("subagent failed:")),
        "the failure reason is on the wire"
    );
}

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
//!    then `Done`.
//!
//! Cancel-path cases (5-6) live in `background_subagent_cancel.rs`; this
//! file exercises the delivery contract (1-4). Several results landing in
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
use opencoder_store::{Store, SubagentStatus, TursoStore};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn background_subagent_result_is_delivered_before_the_run_ends() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(Scripted {
        requests: Mutex::new(Vec::new()),
        parent_calls: AtomicUsize::new(0),
        child_calls: AtomicUsize::new(0),
        child_blocks_again: false,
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
    assert!(
        waiting < finished,
        "the wait precedes the delivery: {waiting} vs {finished}"
    );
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
    let notification_text = |r: &ChatRequest| -> Option<String> {
        r.messages
            .iter()
            .find(|m| m.synthetic && m.display.as_deref().is_some_and(is_notification_header))
            .map(Message::text)
    };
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

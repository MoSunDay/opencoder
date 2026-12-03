//! Behavior tests for `runner::bg_wait::wait`: the `Proceed` exit (a result
//! injected) and the serial-delivery contract (one injected result per wait,
//! the rest parked and still pending). The cancel exits and `settle_wait`
//! are in the sibling `bg_wait_cancel_tests.rs`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use opencoder_core::{resolve_agent, Config, Role, ToolOutput};
use opencoder_llm::{ChatStream, MockChatClient};

use super::super::bg::{BackgroundDone, Incoming};
use super::super::compact_step::TurnGuards;
use super::{wait, WaitOutcome};
use crate::runner::SessionEvent;
use crate::SessionState;

pub(super) fn session(config: Config, mock: Arc<dyn ChatStream>) -> SessionState {
    SessionState::new(
        "bg-wait",
        resolve_agent("act").unwrap(),
        config,
        mock,
        std::env::temp_dir(),
    )
}

pub(super) fn plain_session() -> SessionState {
    session(
        Config {
            model: "m/g".into(),
            ..Config::default()
        },
        Arc::new(MockChatClient::new()),
    )
}

pub(super) fn done(call_id: &str, output: &str, is_error: bool) -> BackgroundDone {
    BackgroundDone {
        call_id: call_id.into(),
        output: if is_error {
            ToolOutput::err(output)
        } else {
            ToolOutput::ok(output)
        },
        name: None,
        persisted: false,
    }
}

pub(super) fn guards() -> (
    VecDeque<String>,
    crate::tool_guard::FailureMap,
    Option<(String, serde_json::Value)>,
) {
    (VecDeque::new(), HashMap::new(), None)
}

pub(super) fn statuses(events: &[SessionEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|ev| match ev {
            SessionEvent::Status(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}
// ---- wait ----

#[tokio::test]
async fn wait_returns_proceed_once_a_result_arrives_and_is_injected() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started();
    let tx = hub.sender();
    tokio::spawn(async move {
        tx.send(Incoming::Done(done("call-1", "late result", false)))
            .await
            .unwrap();
    });
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut events = Vec::new();
    let out = wait(
        &mut session,
        &HashMap::new(),
        &mut |ev| events.push(ev),
        &mut rx,
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();
    assert_eq!(out, WaitOutcome::Proceed);
    assert!(!hub.has_pending(), "pending count drained");
    let last = session.messages.last().unwrap();
    assert_eq!(last.role, Role::User);
    assert!(last.text().contains("late result"));
    assert_eq!(
        statuses(&events),
        vec![
            "waiting for 1 background subagent(s)".to_string(),
            "background subagent call-1 finished".to_string(),
        ]
    );
}

#[tokio::test]
async fn wait_reports_proceed_for_a_result_already_queued() {
    // The frame may land between the loop-top delivery and the wait (or
    // between two of its iterations): picked up by the loop-top delivery
    // inside `wait`, it must still count as an injection, otherwise the
    // loop would skip the model turn that answers it. Nothing is parked, so
    // no "waiting" status either.
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started();
    hub.sender()
        .send(Incoming::Done(done("call-1", "queued result", false)))
        .await
        .unwrap();
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut events = Vec::new();
    let out = wait(
        &mut session,
        &HashMap::new(),
        &mut |ev| events.push(ev),
        &mut rx,
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();
    assert_eq!(out, WaitOutcome::Proceed);
    assert!(session
        .messages
        .last()
        .unwrap()
        .text()
        .contains("queued result"));
    assert!(!hub.has_pending());
    assert_eq!(
        statuses(&events),
        vec!["background subagent call-1 finished".to_string()],
        "no waiting status: the wait never parked"
    );
}

/// Serial delivery when a burst is already queued: the wait injects exactly
/// one result and returns at once; the rest stay parked -- still pending --
/// and each later wait injects one more, until a final wait finds nothing
/// and redrains.
#[tokio::test]
async fn wait_returns_after_the_first_of_several_queued_results() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    let tx = hub.sender();
    for (id, text) in [
        ("call-1", "first"),
        ("call-2", "second"),
        ("call-3", "third"),
    ] {
        hub.spawn_started();
        tx.send(Incoming::Done(done(id, text, false)))
            .await
            .unwrap();
    }
    let (mut doom, mut failures, mut bash_first) = guards();
    let guards = &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first);
    let mut events = Vec::new();

    let out = wait(
        &mut session,
        &HashMap::new(),
        &mut |ev| events.push(ev),
        &mut rx,
        guards,
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        WaitOutcome::Proceed,
        "the first result is answered now"
    );
    assert_eq!(session.messages.len(), 1, "exactly one notification");
    assert_eq!(
        session.messages[0].text(),
        "first",
        "the body is the result alone"
    );
    assert_eq!(hub.pending_count(), 2, "two results still parked");
    assert_eq!(
        statuses(&events),
        vec!["background subagent call-1 finished".to_string()],
        "no waiting status: the wait never parked"
    );

    for (round, text) in ["second", "third"].into_iter().enumerate() {
        let out = wait(&mut session, &HashMap::new(), &mut |_| {}, &mut rx, guards)
            .await
            .unwrap();
        assert_eq!(out, WaitOutcome::Proceed, "round {round}");
        assert_eq!(session.messages.len(), round + 2, "one more per round");
        assert!(session.messages.last().unwrap().text().contains(text));
    }
    assert!(!hub.has_pending(), "everything was really injected");

    // Nothing left: the wait has nothing to answer and hands control back.
    let out = wait(&mut session, &HashMap::new(), &mut |_| {}, &mut rx, guards)
        .await
        .unwrap();
    assert_eq!(out, WaitOutcome::Redrain);
    assert_eq!(session.messages.len(), 3);
}

/// Serial delivery for a burst that lands while parked: the result received
/// by the parked wait is injected and answered at once; the one landing right
/// behind it stays queued (pending) for the next round instead of being
/// merged into this one.
#[tokio::test]
async fn wait_answers_the_result_it_was_parked_on_and_leaves_the_next_for_later() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    let tx = hub.sender();
    hub.spawn_started();
    hub.spawn_started();
    // Nothing queued yet: the wait parks, then both results land back to back.
    let sender = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        tx.send(Incoming::Done(done("call-1", "first", false)))
            .await
            .unwrap();
        tx.send(Incoming::Done(done("call-2", "second", false)))
            .await
            .unwrap();
    });
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut events = Vec::new();
    let out = wait(
        &mut session,
        &HashMap::new(),
        &mut |ev| events.push(ev),
        &mut rx,
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();
    sender.await.unwrap();
    assert_eq!(out, WaitOutcome::Proceed);
    assert_eq!(session.messages.len(), 1, "exactly one notification");
    assert_eq!(
        session.messages[0].text(),
        "first",
        "the body is the result alone"
    );
    assert!(hub.has_pending(), "the second result is still pending");
    assert_eq!(
        statuses(&events),
        vec![
            "waiting for 2 background subagent(s)".to_string(),
            "background subagent call-1 finished".to_string(),
        ],
        "parked once, then answered the first result only"
    );

    // Next round: the second result, alone.
    let (mut doom, mut failures, mut bash_first) = guards();
    let out = wait(
        &mut session,
        &HashMap::new(),
        &mut |_| {},
        &mut rx,
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();
    assert_eq!(out, WaitOutcome::Proceed);
    assert_eq!(session.messages[1].text(), "second");
    assert!(!hub.has_pending());
}

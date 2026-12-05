//! Behavior tests for `runner::bg_wait::wait`: the `Proceed` exit (a result
//! injected) and the serial-delivery contract (one injected result per wait,
//! the rest parked and still pending). The cancel exits and `settle_wait`
//! are in the sibling `bg_wait_cancel_tests.rs`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::{Config, Role, ToolOutput, resolve_agent};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_store::{Delivery, SessionInput};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::super::bg::{BackgroundDone, Incoming};
use super::super::compact_step::TurnGuards;
use super::super::run_loop;
use super::super::test_fixtures::make_session_with_client;
use super::{WaitOutcome, wait};
use crate::SessionState;
use crate::runner::SessionEvent;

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
    assert!(
        session
            .messages
            .last()
            .unwrap()
            .text()
            .contains("queued result")
    );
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

// ---- closed channel ----

/// A closed channel with results still pending can never make progress.
/// Returning `Redrain` there used to bounce the run loop between the idle
/// boundary and this wait in a hot spin (pending > 0 keeps re-parking the
/// run); now the wait ends the run as `Cancelled`, so `settle_wait` emits
/// the terminal frames once and the run guard cleans up.
#[tokio::test]
async fn closed_channel_with_pending_results_ends_the_run_instead_of_spinning() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    // Swapping the hub's sender for a fresh run closes `rx`'s channel (no
    // other clone exists); the pending result belongs to the counters, not
    // the channel, so it is still counted after the swap.
    drop(hub.begin_run());
    hub.spawn_started();
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut events = Vec::new();
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        super::settle_wait(
            &mut session,
            &HashMap::new(),
            &mut |ev| events.push(ev),
            &mut rx,
            &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
        ),
    )
    .await
    .expect("the wait must not spin on a closed channel")
    .unwrap();
    assert_eq!(out, WaitOutcome::Cancelled);
    assert_eq!(
        statuses(&events),
        vec![
            "waiting for 1 background subagent(s)".to_string(),
            "interrupted".to_string(),
        ],
        "the cancelled exit emits its status and the terminal frame"
    );
    assert!(matches!(events.last(), Some(SessionEvent::Done)));
    assert!(session.messages.is_empty(), "nothing was injected");
    assert!(hub.has_pending(), "the undeliverable result stays pending");
}

// ---- run_loop: a bare control command steered while detached children are pending ----

/// Steer of a bare control command (here `/plan`) while the run is parked on
/// a detached subagent. Before the fix the steer helper emitted `Done`
/// itself, the loop broke on it and the run guard cancelled the live child
/// and dropped its result -- violating the drain invariant ("`Done` stays
/// withheld until every detached subagent has reported"). Now the loop
/// re-enters the idle boundary instead: the child keeps running, its result
/// is injected, the model answers it, and `Done` is emitted exactly once,
/// after the injection.
#[tokio::test]
async fn bare_command_steer_keeps_background_alive() {
    let (mut session, store, client) = make_session_with_client("bg-steer").await;
    store
        .admit_input(&SessionInput {
            seq: None,
            id: "steer-plan".into(),
            session_id: "bg-steer".into(),
            delivery: Delivery::Steer,
            prompt: "/plan".into(),
            images: vec![],
            admitted_seq: 0,
            promoted_seq: None,
            display_text: None,
        })
        .await
        .unwrap();
    let hub = session.background.clone();
    let token = CancellationToken::new();
    hub.register_cancel("call-bg", token.clone());

    // The run swaps in a fresh channel pair when it begins, so the fake
    // detached child is counted and wired from inside the first frame the
    // loop emits (`SteerConsumed`), and reports once the loop is parked on
    // the wait -- deregistering its cancel token first, exactly like the
    // real detached task does before it sends `Done`.
    let armed: Arc<Mutex<Option<mpsc::Sender<Incoming>>>> = Arc::new(Mutex::new(None));
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let (hub_e, armed_e, events_e) = (hub.clone(), armed.clone(), events.clone());
    let mut on_event = move |ev: SessionEvent| {
        match &ev {
            SessionEvent::SteerConsumed { .. } => {
                let mut slot = armed_e.lock().unwrap();
                if slot.is_none() {
                    hub_e.spawn_started();
                    *slot = Some(hub_e.sender());
                }
            }
            SessionEvent::Status(s) if s.starts_with("waiting for ") => {
                let tx = armed_e.lock().unwrap().clone().expect("armed");
                hub_e.remove_cancel("call-bg");
                tx.try_send(Incoming::Done(done("call-bg", "late result", false)))
                    .unwrap();
            }
            _ => {}
        }
        events_e.lock().unwrap().push(ev);
    };
    run_loop(&mut session, &HashMap::new(), &mut on_event, false)
        .await
        .unwrap();

    assert!(
        !token.is_cancelled(),
        "the live background subagent must survive the steer"
    );
    assert!(!hub.has_pending(), "its result was really injected");
    let injected: Vec<String> = session
        .messages
        .iter()
        .filter(|m| m.synthetic)
        .map(|m| m.text())
        .collect();
    assert_eq!(injected, ["late result".to_string()]);
    // The model answered it: one request, carrying the notification last.
    let requests = client.requests();
    assert_eq!(requests.len(), 1, "one model turn for the injected result");
    assert_eq!(requests[0].messages.last().unwrap().text(), "late result");
    // Done: exactly once, after the injection, as the last frame.
    let events = events.lock().unwrap();
    let finished = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("background subagent ") && s.ends_with(" finished")))
        .expect("the injection must be announced");
    let dones: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, ev)| matches!(ev, SessionEvent::Done))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        dones,
        [events.len() - 1],
        "exactly one Done, the last frame; injection at {finished}"
    );
    assert!(
        dones[0] > finished,
        "Done follows the injection: {:?} vs {finished}",
        dones
    );
}

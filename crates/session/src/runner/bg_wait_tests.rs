//! Behavior tests for `runner::bg_wait::wait`: the `Proceed` exit (a result
//! injected) and the serial-delivery contract (one injected result per wait,
//! the rest parked and still pending). The cancel exits and `settle_wait`
//! are in the sibling `bg_wait_cancel_tests.rs`. The run_loop-level case at
//! the end pins the gated input contract of a parked run: a steer admitted
//! while detached subagents are pending is held until the result is injected.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::{resolve_agent, Config, Message, Role, ToolOutput};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_store::{Delivery, SessionInput};
use tokio_util::sync::CancellationToken;

use super::super::bg::{BackgroundDone, BackgroundKind, Incoming};
use super::super::compact_step::TurnGuards;
use super::super::run_loop;
use super::super::test_fixtures::make_session_with_client;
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
        kind: BackgroundKind::Subagent,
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
    hub.spawn_started("call-1");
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
    hub.spawn_started("call-1");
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
        hub.spawn_started(id);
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
    hub.spawn_started("call-1");
    hub.spawn_started("call-2");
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
    hub.spawn_started("call-1");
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

/// A bare control command (here `/plan`) steered while the run is parked on
/// a detached subagent is HELD until the child's result was injected.
///
/// The loop-top steer claim is gated on the run's pending detached
/// subagents (`claim_steers_after_background`), exactly like the two drain
/// entries in `drain.rs`: while the run waits, the steer row stays in the
/// store -- neither applied nor dropped, and never absorbed ahead of the
/// result it races with. Before the gate the claim ran ungated at the very
/// top of the loop, so a steer admitted during the park was consumed on the
/// first poll-tick wake (`SteerConsumed` before the injection, the mode
/// switch landing ahead of the child's findings). Now the order is pinned:
/// the wait wakes on the pending steer, re-parks WITHOUT claiming it, the
/// result is injected and announced, and only then does the loop claim the
/// steer, apply the switch and end with exactly one `Done` after the
/// injection. The live child survives the whole run: the run guard never
/// fires its cancel token. (Only the gate is pinned here; "answer an injected
/// result before anything else" is the drain-mode rule covered by
/// `drain_bg_gate_tests.rs` and `background_subagent_delivery.rs`.)
#[tokio::test]
async fn bare_command_steer_is_held_until_background_result_injected() {
    let (mut session, store, _client) = make_session_with_client("bg-steer").await;
    let hub = session.background.clone();
    let token = CancellationToken::new();
    hub.register_cancel("call-bg", token.clone());
    // The first user turn drives the run into its first model round, whose
    // idle boundary parks on the (fake) detached child below.
    session.record(Message::user("u1", "go")).await;

    // `run_loop` resets the hub counters in `begin_run`, so the fake child
    // cannot be armed before the call: it is counted from inside the FIRST
    // frame the loop emits, i.e. before the run's first idle boundary.
    let armed = Arc::new(AtomicBool::new(false));
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let (events_e, armed_e, hub_e) = (events.clone(), armed.clone(), hub.clone());
    let mut on_event = move |ev: SessionEvent| {
        if !armed_e.swap(true, Ordering::SeqCst) {
            hub_e.spawn_started("call-bg");
        }
        events_e.lock().unwrap().push(ev);
    };

    // The user steers a bare `/plan` once the run is parked, then holds the
    // child for >= 2 poll ticks: the wait wakes on the pending steer and the
    // loop re-enters the idle boundary with the steer still pending before
    // the result lands -- the gate must hold it every time. Exactly like the
    // real detached task, the child deregisters its cancel token before it
    // sends `Done` through the CURRENT run's sender.
    let firer =
        tokio::spawn({
            let events = events.clone();
            let store = store.clone();
            let hub = hub.clone();
            async move {
                while !events.lock().unwrap().iter().any(
                    |ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("waiting for ")),
                ) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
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
                tokio::time::sleep(Duration::from_millis(700)).await;
                hub.remove_cancel("call-bg");
                hub.sender()
                    .send(Incoming::Done(done("call-bg", "late result", false)))
                    .await
                    .unwrap();
            }
        });
    run_loop(&mut session, &HashMap::new(), &mut on_event, false)
        .await
        .unwrap();
    firer.await.unwrap();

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
    assert!(
        store
            .pending_inputs(&session.id, Delivery::Steer)
            .await
            .unwrap()
            .is_empty(),
        "the steer was applied after the injection, not dropped"
    );

    let events = events.lock().unwrap();
    let finished = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("background subagent ") && s.ends_with(" finished")))
        .expect("the injection must be announced");
    let parks = events
        .iter()
        .filter(|ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("waiting for ")))
        .count();
    assert!(
        parks >= 2,
        "the run re-parked on the pending steer before the result: {parks} parks"
    );
    // THE regression pin: the steer is claimed only after the result landed.
    let steer_at = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::SteerConsumed { .. }))
        .expect("the steer must be consumed once the gate opened");
    assert!(
        steer_at > finished,
        "SteerConsumed follows the injection: {steer_at} vs {finished}"
    );
    let switch_at = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::AgentSwitch(a) if a == "plan"))
        .expect("the bare /plan steer switches the agent");
    assert!(
        switch_at > finished,
        "AgentSwitch(plan) follows the injection: {switch_at} vs {finished}"
    );
    assert_eq!(session.agent.name, "plan");
    // Done: exactly once, after the injection, as the last frame.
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

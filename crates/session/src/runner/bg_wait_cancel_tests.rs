//! Cancel-side behavior of `runner::bg_wait`: a parent hard-cancel or a
//! turn cancel while parked on the background wait forwards the buffered
//! child frames but never injects a result (the hub keeps it pending, the
//! turn token is reset for a redrain), and `settle_wait` still emits the
//! terminal frames on the way out. The `Proceed` exits and the
//! serial-delivery contract of the wait are in the sibling `bg_wait_tests.rs`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use super::super::bg::Incoming;
use super::super::compact_step::TurnGuards;
use super::super::steer::is_turn_cancelled;
use super::bg_wait_tests::{done, guards, plain_session, statuses};
use super::{WaitOutcome, settle_wait, wait};
use crate::SharedCancel;
use crate::runner::SessionEvent;

#[tokio::test]
async fn wait_on_parent_cancel_forwards_frames_but_never_injects_results() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started("call-1");
    let tx = hub.sender();
    let cancel = CancellationToken::new();
    session.cancel = Some(cancel.clone());
    // The wait runs on a task of this single-threaded runtime and is polled
    // only while the test awaits: `parked` tells when it sits in the select,
    // so the frames and the cancel below land before it is polled again
    // (biased: the cancel arm wins, the result is never delivered).
    let parked = Arc::new(tokio::sync::Notify::new());
    let handle = {
        let parked = parked.clone();
        tokio::spawn(async move {
            let (mut doom, mut failures, mut bash_first) = guards();
            let mut events = Vec::new();
            let out = wait(
                &mut session,
                &HashMap::new(),
                &mut |ev| {
                    if matches!(ev, SessionEvent::Status(_)) {
                        parked.notify_one();
                    }
                    events.push(ev);
                },
                &mut rx,
                &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
            )
            .await
            .unwrap();
            (out, session, events)
        })
    };
    parked.notified().await;
    tx.send(Incoming::Event(SessionEvent::TextDelta(
        "child frame".into(),
    )))
    .await
    .unwrap();
    tx.send(Incoming::Done(done("call-1", "never to land", false)))
        .await
        .unwrap();
    cancel.cancel();
    let (out, session, events) = handle.await.unwrap();
    assert_eq!(out, WaitOutcome::Cancelled);
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, SessionEvent::TextDelta(t) if t == "child frame")),
        "buffered child frames are forwarded"
    );
    assert!(
        session.messages.is_empty(),
        "no result is injected on cancel"
    );
    assert!(hub.has_pending(), "the result was not consumed");
}

#[tokio::test]
async fn wait_on_turn_cancel_resets_the_token_and_redrains() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let rx = hub.begin_run();
    hub.spawn_started("call-1");
    let shared: SharedCancel = Arc::new(Mutex::new(CancellationToken::new()));
    session.turn_cancel = Some(shared.clone());
    let parked = Arc::new(tokio::sync::Notify::new());
    let parked_tx = parked.clone();
    let (mut doom, mut failures, mut bash_first) = guards();
    let handle = tokio::spawn(async move {
        let mut rx = rx;
        let out = wait(
            &mut session,
            &HashMap::new(),
            &mut |_| parked.notify_one(),
            &mut rx,
            &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
        )
        .await
        .unwrap();
        (out, session)
    });
    parked_tx.notified().await;
    shared.lock().unwrap().cancel();
    let (out, session) = handle.await.unwrap();
    assert_eq!(out, WaitOutcome::Redrain, "nothing was injected");
    assert!(!is_turn_cancelled(&session), "the token was reset");
    assert!(hub.has_pending(), "the subagent is still pending");
    assert!(session.messages.is_empty());
}

#[tokio::test]
async fn settle_wait_emits_terminal_frames_on_cancel() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started("call-1");
    let cancel = CancellationToken::new();
    cancel.cancel();
    session.cancel = Some(cancel);
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut events = Vec::new();
    let out = settle_wait(
        &mut session,
        &HashMap::new(),
        &mut |ev| events.push(ev),
        &mut rx,
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();
    assert_eq!(out, WaitOutcome::Cancelled);
    assert_eq!(
        statuses(&events),
        vec![
            "waiting for 1 background subagent(s)".to_string(),
            "interrupted".to_string(),
        ]
    );
    assert!(matches!(events.last(), Some(SessionEvent::Done)));
}

/// Frames buffered behind a `Done` marker still reach the sink: a `Done` on
/// the channel only means "this child's stream ended", so forwarding must
/// not stop at it. [A, Done, B] forwards A and B, nothing is injected (the
/// run is ending), and the cancelled exit emits its terminal frame once.
#[tokio::test]
async fn forward_buffered_skips_done_keeps_events() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started("call-1");
    hub.spawn_started("call-2");
    let tx = hub.sender();
    let cancel = CancellationToken::new();
    session.cancel = Some(cancel.clone());
    let parked = Arc::new(tokio::sync::Notify::new());
    let handle = {
        let parked = parked.clone();
        tokio::spawn(async move {
            let (mut doom, mut failures, mut bash_first) = guards();
            let mut events = Vec::new();
            let out = settle_wait(
                &mut session,
                &HashMap::new(),
                &mut |ev| {
                    if matches!(ev, SessionEvent::Status(_)) {
                        parked.notify_one();
                    }
                    events.push(ev);
                },
                &mut rx,
                &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
            )
            .await
            .unwrap();
            (out, session, events)
        })
    };
    parked.notified().await;
    let frame = |t: &str| Incoming::Event(SessionEvent::TextDelta(t.into()));
    tx.send(frame("A")).await.unwrap();
    tx.send(Incoming::Done(done("call-1", "never to land", false)))
        .await
        .unwrap();
    tx.send(frame("B")).await.unwrap();
    cancel.cancel();
    let (out, session, events) = handle.await.unwrap();
    assert_eq!(out, WaitOutcome::Cancelled);
    let deltas: Vec<&str> = events
        .iter()
        .filter_map(|ev| match ev {
            SessionEvent::TextDelta(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas,
        ["A", "B"],
        "every frame around the Done is forwarded"
    );
    assert!(
        session.messages.is_empty(),
        "no result is injected on cancel"
    );
    assert!(hub.has_pending(), "the result was not consumed");
    assert_eq!(
        events
            .iter()
            .filter(|ev| matches!(ev, SessionEvent::Done))
            .count(),
        1,
        "exactly one terminal Done handling overall"
    );
    assert!(matches!(events.last(), Some(SessionEvent::Done)));
}

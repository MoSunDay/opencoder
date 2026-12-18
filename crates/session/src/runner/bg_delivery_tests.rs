//! Tests for `deliver_pending`, the serial delivery of finished background
//! results into the parent transcript: at most one injection per call, in
//! report order (parked results first), parking the rest without counting
//! them as delivered, with one compaction evaluation per injection. The
//! model-visible notification itself is covered by the sibling
//! `bg_notification_tests.rs`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use opencoder_core::config::CompactionConfig;
use opencoder_core::{resolve_agent, Config, Message, ToolOutput};
use opencoder_llm::{ChatStream, LlmEvent, MockChatClient, RequestPurpose};

use super::super::bg::{BackgroundDone, BackgroundKind, Incoming};
use super::super::compact_step::TurnGuards;
use super::deliver_pending;
use crate::runner::SessionEvent;
use crate::SessionState;

fn text_done(text: &str) -> LlmEvent {
    LlmEvent::Completed {
        text: text.into(),
        tool_calls: vec![],
        usage: None,
    }
}

fn session(config: Config, mock: Arc<dyn ChatStream>) -> SessionState {
    SessionState::new(
        "bg-wait",
        resolve_agent("act").unwrap(),
        config,
        mock,
        std::env::temp_dir(),
    )
}

fn plain_session() -> SessionState {
    session(
        Config {
            model: "m/g".into(),
            ..Config::default()
        },
        Arc::new(MockChatClient::new()),
    )
}

/// Auto-compaction armed at a tiny budget so every injection trips it.
fn compacting_session(mock: Arc<MockChatClient>) -> SessionState {
    session(
        Config {
            model: "m/g".into(),
            compaction: CompactionConfig {
                auto: true,
                context_threshold: 40,
                tail_turns: 0,
                reserved: 0,
                buffer: None,
            },
            ..Config::default()
        },
        mock,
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

fn guards() -> (
    VecDeque<String>,
    crate::tool_guard::FailureMap,
    Option<(String, serde_json::Value)>,
) {
    (VecDeque::new(), HashMap::new(), None)
}

fn request_text(req: &opencoder_llm::ChatRequest) -> String {
    req.messages
        .iter()
        .map(|m| m.text())
        .collect::<Vec<_>>()
        .join("\n")
}

// ---- deliver_pending ----

/// Serial delivery: one call injects exactly one result (the first in
/// report order) and parks the rest in the stash -- still pending, so the
/// run stays alive until each has really been injected. Child frames are
/// still forwarded, before the result they precede.
#[tokio::test]
async fn deliver_pending_injects_one_result_and_parks_the_rest() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    let tx = hub.sender();
    for id in ["call-1", "call-2", "call-3"] {
        hub.spawn_started(id);
        tx.send(Incoming::Event(SessionEvent::TextDelta(format!(
            "{id} frame"
        ))))
        .await
        .unwrap();
        tx.send(Incoming::Done(done(
            id,
            &format!("{id} result"),
            id == "call-2",
        )))
        .await
        .unwrap();
    }
    assert_eq!(hub.pending_count(), 3);
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut events = Vec::new();
    let injected = deliver_pending(
        &mut session,
        &HashMap::new(),
        &mut |ev| events.push(ev),
        &mut rx,
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();

    assert_eq!(injected, 1, "exactly one result per call");
    assert_eq!(session.messages.len(), 1, "one notification recorded");
    assert!(session.messages[0].synthetic);
    assert_eq!(
        session.messages[0].text(),
        "call-1 result",
        "the injected body is the result text alone"
    );
    assert_eq!(
        hub.pending_count(),
        2,
        "parked results keep counting as pending"
    );
    // Every frame was forwarded (frames before the result they precede),
    // and only the injected result is announced.
    let kinds: Vec<String> = events
        .iter()
        .map(|ev| match ev {
            SessionEvent::TextDelta(t) => t.clone(),
            SessionEvent::Status(s) => s.clone(),
            other => panic!("unexpected event: {other:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            "call-1 frame",
            "background subagent call-1 finished",
            "call-2 frame",
            "call-3 frame",
        ]
    );
}

/// A `Done` whose id is not pending (a duplicate of an already-injected
/// result, or one recovered from the task row) is dropped: it is neither
/// injected nor parked, and the pending set stays untouched.
#[tokio::test]
async fn deliver_pending_drops_a_done_for_an_unknown_or_retired_id() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    let tx = hub.sender();
    tx.send(Incoming::Done(done("call-x", "never spawned", false)))
        .await
        .unwrap();
    hub.spawn_started("call-1");
    hub.mark_delivered("call-1");
    tx.send(Incoming::Done(done("call-1", "already injected", false)))
        .await
        .unwrap();
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut events = Vec::new();
    assert_eq!(
        deliver_pending(
            &mut session,
            &HashMap::new(),
            &mut |ev| events.push(ev),
            &mut rx,
            &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
        )
        .await
        .unwrap(),
        0,
        "nothing is injected for an unknown or retired id"
    );
    assert!(session.messages.is_empty(), "no notification recorded");
    assert!(!hub.has_pending(), "the pending set is untouched");
    assert!(
        hub.pop_stashed().is_none(),
        "a dropped duplicate is not parked either"
    );
}

/// Follow-up calls drain the park in FIFO order, ahead of anything that
/// reported later (a parked result is older than a result still queued), and
/// the pending count only drops as results are really injected.
#[tokio::test]
async fn deliver_pending_drains_parked_results_in_order_before_newer_ones() {
    let mut session = plain_session();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    let tx = hub.sender();
    for id in ["call-1", "call-2", "call-3"] {
        hub.spawn_started(id);
        tx.send(Incoming::Done(done(id, &format!("{id} result"), false)))
            .await
            .unwrap();
    }
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut on_event = |_| {};
    let guards = &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first);
    assert_eq!(
        deliver_pending(
            &mut session,
            &HashMap::new(),
            &mut on_event,
            &mut rx,
            guards
        )
        .await
        .unwrap(),
        1
    );
    // A result reported after the parked ones lands on the channel.
    hub.spawn_started("call-4");
    tx.send(Incoming::Done(done("call-4", "call-4 result", false)))
        .await
        .unwrap();
    assert_eq!(hub.pending_count(), 3);
    for (round, id) in ["call-2", "call-3", "call-4"].into_iter().enumerate() {
        assert_eq!(
            deliver_pending(
                &mut session,
                &HashMap::new(),
                &mut on_event,
                &mut rx,
                guards
            )
            .await
            .unwrap(),
            1,
            "round {round}: one parked result injected"
        );
        let last = session.messages.last().unwrap();
        assert_eq!(
            last.text(),
            format!("{id} result"),
            "round {round}: expected {id}"
        );
        assert_eq!(hub.pending_count(), 2 - round);
    }
    assert!(!hub.has_pending(), "every result was marked delivered");
    assert_eq!(session.messages.len(), 4);
    // Nothing left anywhere: an idle call injects nothing.
    assert_eq!(
        deliver_pending(
            &mut session,
            &HashMap::new(),
            &mut on_event,
            &mut rx,
            guards
        )
        .await
        .unwrap(),
        0
    );
}

#[tokio::test]
async fn deliver_pending_compacts_between_injections_not_after_the_burst() {
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![text_done("SUMMARY ONE")])
            .push_script(vec![text_done("SUMMARY TWO")]),
    );
    let mut session = compacting_session(mock.clone());
    session.messages.push(Message::user("u1", "first turn"));
    session.messages.push(Message::assistant("a1"));
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    let tx = hub.sender();
    hub.spawn_started("call-1");
    hub.spawn_started("call-2");
    tx.send(Incoming::Done(done("call-1", "first result alpha", false)))
        .await
        .unwrap();
    tx.send(Incoming::Done(done("call-2", "second result beta", false)))
        .await
        .unwrap();

    let (mut doom, mut failures, mut bash_first) = guards();
    doom.push_back("stale signature".to_string());
    deliver_pending(
        &mut session,
        &HashMap::new(),
        &mut |_| {},
        &mut rx,
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();

    // First round: only the first result went in, with its own compaction.
    let requests = mock.requests();
    assert_eq!(requests.len(), 1, "one summary for the one injected result");
    assert_eq!(requests[0].purpose, RequestPurpose::Compaction);
    let first = request_text(&requests[0]);
    assert!(
        first.contains("first result alpha"),
        "the first summary sees the first result"
    );
    assert!(
        !first.contains("second result beta"),
        "the second result is parked until the next round"
    );
    assert!(hub.has_pending(), "the parked result keeps the run alive");

    // Second round (the next LLM round's delivery): the parked result goes
    // in, evaluated against the transcript as the first compaction left it.
    deliver_pending(
        &mut session,
        &HashMap::new(),
        &mut |_| {},
        &mut rx,
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();

    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "one summary per injected result");
    assert_eq!(requests[1].purpose, RequestPurpose::Compaction);
    let second = request_text(&requests[1]);
    assert!(
        second.contains("second result beta"),
        "the second summary sees the second result"
    );
    assert!(
        second.contains("SUMMARY ONE"),
        "the second summary builds on the first one"
    );
    assert!(doom.is_empty(), "a compaction clears the turn guards");
    // Final transcript: the second summary + nothing else (tail_turns 0).
    assert_eq!(session.messages.len(), 1);
    assert!(session.messages[0].text().contains("SUMMARY TWO"));
    assert!(!hub.has_pending());
}

//! Behavior tests for `runner::bg` -- the hub: per-run channel handoff and
//! ordering, pending accounting, the result stash of serial delivery (plus
//! the shared result-size cap `truncate_result`), the cancel registry, the
//! run-scoped guard and the session wiring. `ChannelSink` itself (backpressure,
//! terminal-frame guarantee) is covered by the sibling `bg_sink_tests.rs`.

use std::sync::{Arc, Mutex};

use opencoder_core::{resolve_agent, Config, ToolOutput};
use opencoder_llm::MockChatClient;
use tokio_util::sync::CancellationToken;

use super::{
    truncate_result, BackgroundDone, BackgroundGuard, BackgroundHub, Incoming, SubagentSink,
};
use crate::runner::event::Sink;
use crate::{SessionEvent, SessionState};

pub(super) fn delta(text: &str) -> Incoming {
    Incoming::Event(SessionEvent::TextDelta(text.into()))
}

pub(super) fn done_struct(call_id: &str) -> BackgroundDone {
    BackgroundDone {
        call_id: call_id.into(),
        output: ToolOutput::ok("result"),
    }
}

pub(super) fn done(call_id: &str) -> Incoming {
    Incoming::Done(done_struct(call_id))
}

pub(super) fn label(frame: Incoming) -> String {
    match frame {
        Incoming::Event(SessionEvent::TextDelta(t)) => format!("event:{t}"),
        Incoming::Done(d) => format!("done:{}", d.call_id),
        other => panic!("unexpected frame: {other:?}"),
    }
}

// ---- Per-run channel: ordering and handoff ----

#[tokio::test]
async fn begin_run_receiver_yields_events_and_results_in_send_order() {
    let hub = BackgroundHub::new();
    let mut rx = hub.begin_run();
    let tx = hub.sender();
    for i in 0..3 {
        tx.send(delta(&format!("frame-{i}"))).await.unwrap();
    }
    tx.send(done("call-1")).await.unwrap();
    tx.send(delta("after")).await.unwrap();
    tx.send(done("call-2")).await.unwrap();

    // A child's frames precede the Done carrying its result, and two
    // children's results keep their relative order.
    let mut seen = Vec::new();
    for _ in 0..6 {
        seen.push(label(rx.recv().await.unwrap()));
    }
    assert_eq!(
        seen,
        vec![
            "event:frame-0",
            "event:frame-1",
            "event:frame-2",
            "done:call-1",
            "event:after",
            "done:call-2",
        ]
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn begin_run_retires_the_previous_run_sender() {
    let hub = BackgroundHub::new();
    // No run has begun: nothing receives.
    let pre_run = hub.sender();
    assert!(pre_run.send(delta("early")).await.is_err());

    // Run 1 captured its sender; run 1 ended (receiver gone); run 2 began.
    let rx1 = hub.begin_run();
    let stale = hub.sender();
    drop(rx1);
    let mut rx2 = hub.begin_run();
    let fresh = hub.sender();

    // The stale task's send fails and returns its frame instead of
    // leaking it into the new run's stream.
    let err = stale.send(delta("late")).await.unwrap_err();
    assert!(matches!(err.0, Incoming::Event(SessionEvent::TextDelta(t)) if t == "late"));

    fresh.send(delta("fresh")).await.unwrap();
    assert_eq!(label(rx2.recv().await.unwrap()), "event:fresh");
    assert!(rx2.try_recv().is_err());
}

// ---- Pending accounting ----

#[test]
fn pending_count_tracks_spawned_minus_delivered() {
    let hub = BackgroundHub::new();
    assert_eq!(hub.pending_count(), 0);
    assert!(!hub.has_pending());
    hub.spawn_started();
    hub.spawn_started();
    assert_eq!(hub.pending_count(), 2);
    assert!(hub.has_pending());
    hub.mark_delivered();
    assert_eq!(hub.pending_count(), 1);
    assert!(hub.has_pending());
    hub.mark_delivered();
    assert_eq!(hub.pending_count(), 0);
    assert!(!hub.has_pending());
    // A delivery without a matching spawn never underflows into a huge
    // pending count.
    hub.mark_delivered();
    assert_eq!(hub.pending_count(), 0);
    assert!(!hub.has_pending());
}

#[test]
fn begin_run_restarts_the_pending_accounting() {
    let hub = BackgroundHub::new();
    hub.spawn_started();
    assert!(hub.has_pending());
    let _rx = hub.begin_run();
    assert_eq!(hub.pending_count(), 0);
    assert!(!hub.has_pending());
}

// ---- Stash (serial delivery) ----

/// Parked results come back FIFO, and parking one never counts as a delivery.
#[test]
fn stash_is_fifo_and_keeps_its_results_pending() {
    let hub = BackgroundHub::new();
    assert!(hub.pop_stashed().is_none(), "empty stash pops nothing");
    hub.spawn_started();
    hub.spawn_started();
    hub.stash_done(done_struct("call-1"));
    hub.stash_done(done_struct("call-2"));
    assert_eq!(hub.pending_count(), 2, "parking is not delivering");
    let first = hub.pop_stashed().expect("first parked result");
    assert_eq!(first.call_id, "call-1");
    let second = hub.pop_stashed().expect("second parked result");
    assert_eq!(second.call_id, "call-2");
    assert!(hub.pop_stashed().is_none(), "drained");
    assert_eq!(hub.pending_count(), 2, "popping alone is not delivering");
}

/// A fresh run starts with an empty stash: the previous run's parked results
/// die with that run.
#[test]
fn begin_run_clears_the_stash() {
    let hub = BackgroundHub::new();
    hub.stash_done(done_struct("stale"));
    let _rx = hub.begin_run();
    assert!(
        hub.pop_stashed().is_none(),
        "a parked result must not leak into the next run"
    );
}

/// Hard cancel (the run-scoped guard's drop): parked results are dropped with
/// the run -- nothing will answer them.
#[test]
fn guard_drop_clears_parked_results() {
    let hub = Arc::new(BackgroundHub::new());
    hub.stash_done(done_struct("call-1"));
    hub.stash_done(done_struct("call-2"));
    drop(BackgroundGuard::new(hub.clone()));
    assert!(hub.pop_stashed().is_none(), "stash dropped by the guard");
    // Same path when the registry is empty (no live child to cancel).
    hub.stash_done(done_struct("call-3"));
    assert!(!hub.cancel_pending(), "nothing was fired");
    assert!(
        hub.pop_stashed().is_none(),
        "stash dropped by cancel_pending"
    );
}

/// Result-size cap: 0 is off, a text within the limit is returned verbatim,
/// a longer one keeps its first `limit` chars (char-boundary safe, also for
/// multibyte text) and ends with the truncation notice.
#[test]
fn truncate_result_caps_on_char_boundaries_with_a_notice() {
    assert_eq!(truncate_result("abc", 0), "abc", "0 disables the cap");
    assert_eq!(truncate_result("", 5), "", "empty text");
    assert_eq!(truncate_result("abcde", 5), "abcde", "exactly at the limit");
    assert_eq!(truncate_result("abc", 5), "abc", "under the limit");
    assert_eq!(
        truncate_result("abcdef", 3),
        "abc\n[truncated: first 3 of 6 chars]"
    );
    // Multibyte: 8 chars, never split inside a character.
    let text = "日本語の結果です";
    assert_eq!(text.chars().count(), 8);
    assert_eq!(
        truncate_result(text, 3),
        "日本語\n[truncated: first 3 of 8 chars]"
    );
    assert_eq!(truncate_result(text, 8), text, "at the limit, verbatim");
}

// ---- Cancel registry ----

#[test]
fn cancel_pending_fires_registered_tokens_once_and_skips_removed_ones() {
    let hub = BackgroundHub::new();
    assert!(!hub.cancel_pending(), "empty registry fires nothing");

    let live = CancellationToken::new();
    let finished = CancellationToken::new();
    hub.register_cancel("call-1", live.clone());
    hub.register_cancel("call-2", finished.clone());
    hub.remove_cancel("call-2");

    assert!(hub.cancel_pending());
    assert!(live.is_cancelled());
    assert!(!finished.is_cancelled());
    // Drained by the first call: nothing is left to fire.
    assert!(!hub.cancel_pending());
}

#[test]
fn register_cancel_replaces_an_existing_entry_for_the_same_call() {
    let hub = BackgroundHub::new();
    let first = CancellationToken::new();
    let second = CancellationToken::new();
    hub.register_cancel("call-1", first.clone());
    hub.register_cancel("call-1", second.clone());
    assert!(hub.cancel_pending());
    assert!(second.is_cancelled());
    assert!(!first.is_cancelled());
}
// ---- Run guard ----

#[test]
fn guard_drop_cancels_every_live_background_subagent() {
    let hub = Arc::new(BackgroundHub::new());
    let a = CancellationToken::new();
    let b = CancellationToken::new();
    hub.register_cancel("call-1", a.clone());
    hub.register_cancel("call-2", b.clone());
    {
        let _guard = BackgroundGuard::new(hub.clone());
        assert!(!a.is_cancelled());
        assert!(!b.is_cancelled());
    }
    assert!(a.is_cancelled());
    assert!(b.is_cancelled());
    assert!(!hub.cancel_pending(), "guard drained the registry");
}

#[test]
fn guard_drop_leaves_a_deregistered_subagent_alone() {
    let hub = Arc::new(BackgroundHub::new());
    let token = CancellationToken::new();
    hub.register_cancel("call-1", token.clone());
    hub.remove_cancel("call-1");
    drop(BackgroundGuard::new(hub.clone()));
    assert!(!token.is_cancelled());
}

// ---- SessionState wiring ----

#[tokio::test]
async fn session_state_owns_a_functional_background_hub() {
    let session = SessionState::new(
        "bg-hub",
        resolve_agent("act").unwrap(),
        Config::default(),
        Arc::new(MockChatClient::new()),
        std::env::temp_dir(),
    );
    let mut rx = session.background.begin_run();
    session.background.spawn_started();
    session
        .background
        .sender()
        .send(done("call-1"))
        .await
        .unwrap();
    assert!(session.background.has_pending());
    match rx.recv().await.unwrap() {
        Incoming::Done(d) => assert_eq!(d.call_id, "call-1"),
        other => panic!("unexpected frame: {other:?}"),
    }
    session.background.mark_delivered();
    assert!(!session.background.has_pending());
}

// ---- Foreground path: the borrowed parent sink ----

#[test]
fn borrowed_sink_forwards_frames_to_the_parent_closure() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut on_event = {
        let seen = seen.clone();
        move |ev: SessionEvent| seen.lock().unwrap().push(ev)
    };
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut on_event));
    // A shared handle, as a concurrently dispatched tool would hold.
    let shared = sink.clone();
    shared.emit(SessionEvent::TextDelta("one".into()));
    sink.emit(SessionEvent::Done);
    drop((sink, shared));

    let frames = seen.lock().unwrap();
    assert!(matches!(&frames[0], SessionEvent::TextDelta(t) if t == "one"));
    assert!(matches!(&frames[1], SessionEvent::Done));
    assert_eq!(frames.len(), 2);
}

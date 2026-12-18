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
    recorded_truncation, truncate_result, BackgroundDone, BackgroundGuard, BackgroundHub,
    BackgroundKind, Incoming, SubagentSink, TaskRef,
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
        name: None,
        persisted: false,
        kind: BackgroundKind::Subagent,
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
    hub.spawn_started("call-1");
    hub.spawn_started("call-2");
    assert_eq!(hub.pending_count(), 2);
    assert!(hub.has_pending());
    hub.mark_delivered("call-1");
    assert_eq!(hub.pending_count(), 1);
    assert!(hub.has_pending());
    hub.mark_delivered("call-2");
    assert_eq!(hub.pending_count(), 0);
    assert!(!hub.has_pending());
    // A delivery without a matching spawn never underflows into a huge
    // pending count.
    hub.mark_delivered("call-3");
    assert_eq!(hub.pending_count(), 0);
    assert!(!hub.has_pending());
}

#[test]
fn begin_run_restarts_the_pending_accounting() {
    let hub = BackgroundHub::new();
    hub.spawn_started("call-1");
    assert!(hub.has_pending());
    let _rx = hub.begin_run();
    assert_eq!(hub.pending_count(), 0);
    assert!(!hub.has_pending());
}

// ---- Id-keyed pending set ----

/// The pending set is keyed: ids survive until their own delivery, unknown
/// ids are ignored, and the id list is sorted for deterministic callers.
#[test]
fn pending_ids_and_is_pending_follow_the_set() {
    let hub = BackgroundHub::new();
    assert!(hub.pending_ids().is_empty());
    assert!(!hub.is_pending("call-1"));
    hub.spawn_started("call-2");
    hub.spawn_started("call-1");
    assert_eq!(hub.pending_ids(), ["call-1", "call-2"], "sorted output");
    assert!(hub.is_pending("call-1"));
    hub.mark_delivered("call-1");
    assert_eq!(hub.pending_ids(), ["call-2"]);
    assert!(!hub.is_pending("call-1"), "delivery retires the id");
    assert!(hub.is_pending("call-2"), "other ids stay pending");
}

/// Parked results are excluded from recovery by id: the stash exposes the
/// ids it holds.
#[test]
fn parked_ids_expose_the_stash() {
    let hub = BackgroundHub::new();
    assert!(hub.parked_ids().is_empty());
    hub.spawn_started("call-1");
    hub.stash_done(done_struct("call-1"));
    assert!(hub.parked_ids().contains("call-1"));
    assert!(hub.pop_stashed().is_some());
    assert!(
        hub.parked_ids().is_empty(),
        "popping removes it from the park"
    );
}

// ---- Stash (serial delivery) ----

/// Parked results come back FIFO, and parking one never counts as a delivery.
#[test]
fn stash_is_fifo_and_keeps_its_results_pending() {
    let hub = BackgroundHub::new();
    assert!(hub.pop_stashed().is_none(), "empty stash pops nothing");
    hub.spawn_started("call-1");
    hub.spawn_started("call-2");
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
    assert_eq!(truncate_result("abc", 0, None), "abc", "0 disables the cap");
    assert_eq!(truncate_result("", 5, None), "", "empty text");
    assert_eq!(
        truncate_result("abcde", 5, None),
        "abcde",
        "exactly at the limit"
    );
    assert_eq!(truncate_result("abc", 5, None), "abc", "under the limit");
    assert_eq!(
        truncate_result("abcdef", 3, None),
        "abc\n[truncated: first 3 of 6 chars]"
    );
    // Multibyte: 8 chars, never split inside a character.
    let text = "日本語の結果です";
    assert_eq!(text.chars().count(), 8);
    assert_eq!(
        truncate_result(text, 3, None),
        "日本語\n[truncated: first 3 of 8 chars]"
    );
    assert_eq!(
        truncate_result(text, 8, None),
        text,
        "at the limit, verbatim"
    );
}

/// With a persisted task pointer, the notice also carries the `task_result`
/// continuation. The offset is the 1-based line number of the first line
/// after the kept head, so a mid-line cut re-reads the line it cut through
/// (at most one line of overlap) instead of starting mid-word.
#[test]
fn truncate_result_pointer_offsets_are_line_aligned() {
    let ptr = TaskRef {
        task_id: "t-9".into(),
    };
    // Mid-line cut: head "alpha\nbe" cuts through line 2 ("beta"); offset 2
    // re-reads that whole line.
    assert_eq!(
        truncate_result("alpha\nbeta\ngamma", 8, Some(&ptr)),
        "alpha\nbe\n[truncated: first 8 of 16 chars; full result is stored — \
         continue with task_result(task_id=\"t-9\", offset=2)]"
    );
    // A head ending exactly at a newline advances past the completed line:
    // offset 2 is "beta", nothing is re-read twice.
    assert_eq!(
        truncate_result("alpha\nbeta\ngamma", 6, Some(&ptr)),
        "alpha\n\n[truncated: first 6 of 16 chars; full result is stored — \
         continue with task_result(task_id=\"t-9\", offset=2)]"
    );
    // Single-line body: offset 1 re-reads the whole (only) line.
    let cjk = "日本語の結果です";
    assert_eq!(
        truncate_result(cjk, 3, Some(&ptr)),
        "日本語\n[truncated: first 3 of 8 chars; full result is stored — \
         continue with task_result(task_id=\"t-9\", offset=1)]"
    );
}

/// A pointer only matters when the cap actually fires: at limit 0 (off), at
/// or under the limit the text is verbatim and no pointer leaks in.
#[test]
fn truncate_result_pointer_never_appears_without_a_cap() {
    let ptr = TaskRef {
        task_id: "t-9".into(),
    };
    assert_eq!(
        truncate_result("abc", 0, Some(&ptr)),
        "abc",
        "0 disables the cap"
    );
    assert_eq!(
        truncate_result("abc", 5, Some(&ptr)),
        "abc",
        "under the limit"
    );
    assert_eq!(
        truncate_result("abcde", 5, Some(&ptr)),
        "abcde",
        "at the limit"
    );
}

/// Idempotent: a body that already ends with a truncation notice (it was
/// pre-capped once, where persistence was known) is returned unchanged, so a
/// second cap at the delivery site can neither clip the pointer nor
/// misreport the totals.
#[test]
fn truncate_result_is_idempotent_on_an_already_truncated_body() {
    let ptr = TaskRef {
        task_id: "t-9".into(),
    };
    let once = truncate_result("alpha\nbeta\ngamma", 8, Some(&ptr));
    assert_eq!(truncate_result(&once, 8, Some(&ptr)), once);
    // Even a much larger second cap leaves the first notice untouched.
    assert_eq!(truncate_result(&once, 10_000, Some(&ptr)), once);
    // The plain (pointerless) notice guards the same way.
    let plain = truncate_result("abcdef", 3, None);
    assert_eq!(truncate_result(&plain, 3, Some(&ptr)), plain);
    // A body that merely CONTAINS an old notice (as its first line, not its
    // last) still caps: only the last line being a notice means
    // "already truncated".
    let stale = "[truncated: first 3 of 6 chars]\nmore"; // 31 + 1 + 4 = 36 chars
    assert_eq!(
        truncate_result(stale, 10, Some(&ptr)),
        "[truncated\n[truncated: first 10 of 36 chars; full result is stored — \
         continue with task_result(task_id=\"t-9\", offset=1)]"
    );
}

/// The idempotence guard is STRICT: the last line must parse as exactly the
/// notice `truncate_result` writes, AND its recorded kept length must
/// satisfy the CURRENT limit. A result that merely ends with a look-alike
/// line is a plain result and gets capped; a body pre-capped under a larger
/// limit than the one in force now is capped again instead of passing
/// through over-sized.
#[test]
fn truncate_result_guard_parses_the_notice_strictly_and_honours_the_current_limit() {
    // The parser accepts exactly the two shapes this function writes.
    for (line, first) in [
        ("[truncated: first 12 of 34 chars]", Some(12)),
        (
            "[truncated: first 12 of 34 chars; full result is stored — \
             continue with task_result(task_id=\"t-9\", offset=3)]",
            Some(12),
        ),
        ("[truncated: first 12 of 34 chars; ]", Some(12)),
        ("[truncated: first 12 of 0 chars]", Some(12)),
        // The continuation is free-form (`; .*`), only its marker is fixed.
        (
            "[truncated: first 12 of 34 chars; full result is stored]",
            Some(12),
        ),
    ] {
        assert_eq!(recorded_truncation(line), first, "{line:?}");
    }
    for line in [
        "[truncated: first 12 of 34 chars extra]",
        "[truncated: first 12 of 34 characters]",
        "[truncated: first x of 34 chars]",
        "[truncated: first 12 of y chars]",
        "[truncated: first 12 of 34]",
        "[truncated: first 12 of 34 chars;]",
        "[truncated: first 12 or 34 chars]",
        "[truncated: first  12 of 34 chars]",
        "prefix [truncated: first 12 of 34 chars]",
        "[truncated: first -1 of 34 chars]",
        "[truncated: first 12 of 34 chars",
        "[truncated: first 12 of 34 chars]]",
    ] {
        assert_eq!(recorded_truncation(line), None, "{line:?}");
    }

    // A real result ending with a look-alike line is NOT "already
    // truncated": it is capped like any other text (the look-alike is cut
    // through like the content it is).
    let ptr = TaskRef {
        task_id: "t-9".into(),
    };
    let lookalike = format!("{}\n[truncated: first 3 of 6 chars] extra", "a".repeat(16));
    let capped = truncate_result(&lookalike, 10, Some(&ptr));
    assert_eq!(
        capped,
        format!(
            "{}\n[truncated: first 10 of {} chars; full result is stored — \
             continue with task_result(task_id=\"t-9\", offset=1)]",
            "a".repeat(10),
            lookalike.chars().count()
        )
    );
    assert_ne!(
        capped, lookalike,
        "the look-alike line did not pass for a notice"
    );

    // Pre-capped under a LARGER limit than the current one: the recorded
    // first-N (30) exceeds the limit now in force (10), so the body is
    // capped again -- the stale notice is cut through like any other text
    // and the new pointer is computed over the new head.
    let once = truncate_result(&"x".repeat(40), 30, Some(&ptr));
    assert!(once.contains("[truncated: first 30 of 40 chars;"));
    let again = truncate_result(&once, 10, Some(&ptr));
    assert_eq!(
        again,
        format!(
            "{}\n[truncated: first 10 of {} chars; full result is stored — \
             continue with task_result(task_id=\"t-9\", offset=1)]",
            "x".repeat(10),
            once.chars().count()
        )
    );
    // Recorded first-N within the limit (equal or larger limit): untouched.
    assert_eq!(truncate_result(&once, 30, Some(&ptr)), once);
    assert_eq!(truncate_result(&once, 40, Some(&ptr)), once);
    // 0 disables the cap -- a pre-capped body passes through as-is.
    assert_eq!(truncate_result(&once, 0, Some(&ptr)), once);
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
    session.background.spawn_started("call-1");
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
    session.background.mark_delivered("call-1");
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

#[test]
fn pending_counts_tracks_subagents_and_shells_under_unified_has_pending() {
    let hub = BackgroundHub::new();
    assert!(!hub.has_pending());
    assert_eq!(hub.pending_counts(), (0, 0));

    hub.spawn_shell_started("bg-1");
    assert!(hub.has_pending());
    assert_eq!(hub.pending_counts(), (0, 1));
    assert_eq!(hub.pending_count(), 1);
    assert_eq!(
        crate::runner::bg_wait::waiting_status(0, 1),
        "waiting for 1 background shell(s)"
    );

    hub.spawn_started("sub-1");
    assert_eq!(hub.pending_counts(), (1, 1));
    assert_eq!(hub.pending_count(), 2);
    assert_eq!(
        crate::runner::bg_wait::waiting_status(1, 1),
        "waiting for 1 subagent(s), 1 background shell(s)"
    );

    hub.mark_delivered("sub-1");
    assert!(hub.has_pending(), "remaining bg shell keeps run pending");
    assert_eq!(hub.pending_counts(), (0, 1));

    hub.mark_delivered("bg-1");
    assert!(!hub.has_pending());
    assert_eq!(hub.pending_counts(), (0, 0));
}

#[test]
fn truncate_result_with_bg_shell_pointer_is_line_aligned_and_idempotent() {
    use super::{truncate_result_with, ContinuationRef};

    let ptr = ContinuationRef::BgShell("bg-42");
    let capped = truncate_result_with("alpha\nbeta\ngamma", 8, Some(ptr));
    assert_eq!(
        capped,
        "alpha\nbe\n[truncated: first 8 of 16 chars; full output is stored — continue with bg(action=\"read\", id=\"bg-42\", offset=2)]"
    );
    // Exact newline boundary advances cleanly to line 2.
    assert_eq!(
        truncate_result_with("alpha\nbeta\ngamma", 6, Some(ptr)),
        "alpha\n\n[truncated: first 6 of 16 chars; full output is stored — continue with bg(action=\"read\", id=\"bg-42\", offset=2)]"
    );
    // Idempotent at same or larger limit: pointer and total stay intact.
    assert_eq!(truncate_result_with(&capped, 8, Some(ptr)), capped);
    assert_eq!(truncate_result_with(&capped, 100, Some(ptr)), capped);
    // Smaller limit re-truncates strictly.
    let tighter = truncate_result_with(&capped, 4, Some(ptr));
    assert!(tighter.starts_with("alph\n[truncated: first 4 of "));
    assert!(tighter.contains("bg(action=\"read\", id=\"bg-42\", offset=1)"));
}

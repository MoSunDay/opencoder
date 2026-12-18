//! Behavior tests for `runner::bg::ChannelSink`, the detached child's sink:
//! backpressure (droppable stream fragments are shed when the channel is
//! full, structural frames never; a closed channel is tolerated) and the
//! terminal-frame guarantee (the flag records whether a `SubagentEnd` got
//! through, and the detached task synthesizes one from the result when it was
//! shed). The hub itself is covered by the sibling `bg_tests.rs`.

use opencoder_core::ToolOutput;
use tokio::sync::mpsc;

use super::bg_tests::{delta, label};
use super::{
    is_droppable, synthesized_terminal_frame, terminal_summary, ChannelSink, Incoming,
    SubagentSink, CHANNEL_CAPACITY,
};
use crate::SessionEvent;

/// Take every frame currently queued, without waiting for more.
fn drain(rx: &mut mpsc::Receiver<Incoming>) -> Vec<Incoming> {
    let mut frames = Vec::new();
    while let Ok(frame) = rx.try_recv() {
        frames.push(frame);
    }
    frames
}

/// Saturate a channel with delta frames up to its exact capacity.
fn fill(tx: &mpsc::Sender<Incoming>) {
    for i in 0..CHANNEL_CAPACITY {
        tx.try_send(delta(&format!("fill-{i}"))).unwrap();
    }
}

// ---- ChannelSink backpressure ----

#[test]
fn droppable_covers_only_stream_fragments_and_lifecycle_hints() {
    let droppable = [
        SessionEvent::TextDelta(String::new()),
        SessionEvent::ReasoningDelta(String::new()),
        SessionEvent::CompactionDelta(String::new()),
        SessionEvent::LlmUsage {
            total_tokens: 1,
            input_tokens: 1,
            output_tokens: 0,
        },
        SessionEvent::Status("running".into()),
        SessionEvent::LlmRoundStart { started_at_ms: 0 },
        SessionEvent::LlmRoundEnd,
    ];
    for ev in &droppable {
        assert!(is_droppable(ev), "{ev:?}");
    }
    let structural = [
        SessionEvent::Done,
        SessionEvent::Error("boom".into()),
        SessionEvent::ToolStart {
            id: "t1".into(),
            name: "read".into(),
            input: serde_json::json!({}),
        },
        SessionEvent::ToolEnd {
            id: "t1".into(),
            name: "read".into(),
            output: String::new(),
            is_error: false,
            images: Vec::new(),
        },
        SessionEvent::Compaction("summary".into()),
    ];
    for ev in &structural {
        assert!(!is_droppable(ev), "{ev:?}");
    }
}

/// A nested `SubagentChild` frame (a grandchild reporting through a detached
/// child) is graded by its PAYLOAD, not by the wrapper: a wrapped delta is as
/// droppable as a top-level one -- shedding it quietly instead of warning on
/// every frame -- while a wrapped tool boundary or terminal frame stays
/// structural. The recursion goes all the way down.
#[test]
fn droppable_recurses_into_nested_subagent_child_frames() {
    let nested = |ev| SessionEvent::SubagentChild {
        id: "grandchild-1".into(),
        ev: Box::new(ev),
    };
    for ev in [
        nested(SessionEvent::TextDelta("t".into())),
        nested(SessionEvent::ReasoningDelta("r".into())),
        nested(SessionEvent::Status("running".into())),
        nested(nested(SessionEvent::CompactionDelta("c".into()))),
        nested(nested(nested(SessionEvent::LlmRoundEnd))),
    ] {
        assert!(is_droppable(&ev), "{ev:?}");
    }
    for ev in [
        nested(SessionEvent::ToolStart {
            id: "t1".into(),
            name: "read".into(),
            input: serde_json::json!({}),
        }),
        nested(SessionEvent::SubagentEnd {
            id: "child-2".into(),
            ok: true,
            cancelled: false,
            summary: String::new(),
        }),
        nested(nested(SessionEvent::Done)),
        nested(nested(SessionEvent::Error("boom".into()))),
    ] {
        assert!(!is_droppable(&ev), "{ev:?}");
    }
}

#[tokio::test]
async fn channel_sink_sheds_deltas_when_full_and_flows_again_after_a_drain() {
    let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
    let sink = ChannelSink::new(tx.clone());
    fill(&tx);
    // Beyond capacity the delta is shed, not queued, and nothing panics.
    sink.emit(SessionEvent::TextDelta("overflow".into()));

    let frames = drain(&mut rx);
    assert_eq!(frames.len(), CHANNEL_CAPACITY);
    assert!(frames.iter().all(|f| matches!(
        f,
        Incoming::Event(SessionEvent::TextDelta(t)) if t.starts_with("fill-")
    )));

    // Channel empty again: the next frame flows through.
    sink.emit(SessionEvent::TextDelta("after-drain".into()));
    assert_eq!(label(rx.recv().await.unwrap()), "event:after-drain");

    // One freed slot is enough for the next frame; the one after it is shed.
    fill(&tx);
    assert!(rx.recv().await.is_some());
    sink.emit(SessionEvent::TextDelta("fits".into()));
    sink.emit(SessionEvent::TextDelta("shed".into()));
    let frames = drain(&mut rx);
    assert_eq!(frames.len(), CHANNEL_CAPACITY);
    assert_eq!(label(frames[frames.len() - 1].clone()), "event:fits");
}

#[tokio::test]
async fn channel_sink_sheds_a_structural_event_when_full_without_panicking() {
    let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
    let sink = ChannelSink::new(tx.clone());
    fill(&tx);
    sink.emit(SessionEvent::Done);
    let frames = drain(&mut rx);
    assert_eq!(frames.len(), CHANNEL_CAPACITY);
    assert!(frames
        .iter()
        .all(|f| !matches!(f, Incoming::Event(SessionEvent::Done))));
}

#[tokio::test]
async fn channel_sink_tolerates_a_closed_channel() {
    let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
    drop(rx);
    let sink = ChannelSink::new(tx.clone());
    // Stale task after its run ended: both frame classes fail the send.
    sink.emit(SessionEvent::TextDelta("late".into()));
    sink.emit(SessionEvent::Done);
}

// ---- Terminal-frame guarantee ----

fn terminal(id: &str, ok: bool, summary: &str) -> SessionEvent {
    SessionEvent::SubagentEnd {
        id: id.into(),
        ok,
        cancelled: !ok,
        summary: summary.into(),
    }
}

fn end_fields(ev: &SessionEvent) -> (String, bool, bool, String) {
    match ev {
        SessionEvent::SubagentEnd {
            id,
            ok,
            cancelled,
            summary,
        } => (id.clone(), *ok, *cancelled, summary.clone()),
        other => panic!("not a terminal frame: {other:?}"),
    }
}

#[tokio::test]
async fn channel_sink_records_a_terminal_frame_that_reached_the_channel() {
    let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
    let sink = ChannelSink::new(tx);
    assert!(!sink.terminal_enqueued(), "nothing emitted yet");
    sink.emit(SessionEvent::TextDelta("partial".into()));
    sink.emit(SessionEvent::SubagentChild {
        id: "call-1".into(),
        ev: Box::new(SessionEvent::Done),
    });
    assert!(
        !sink.terminal_enqueued(),
        "only a SubagentEnd counts as terminal"
    );
    sink.emit(terminal("call-1", true, "(2 tool calls) done"));
    // The flag lives behind an Arc: every clone of the sink sees it, like
    // the supervisor, the body and the force-cancel fallback share one sink.
    assert!(sink.terminal_enqueued());
    assert!(sink.clone().terminal_enqueued());
    let frames = drain(&mut rx);
    assert_eq!(frames.len(), 3);
    assert!(matches!(
        frames[2],
        Incoming::Event(SessionEvent::SubagentEnd { .. })
    ));
}

#[tokio::test]
async fn channel_sink_leaves_the_flag_unset_while_the_terminal_frame_is_shed() {
    let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
    let sink = ChannelSink::new(tx.clone());
    fill(&tx);
    sink.emit(terminal("call-1", false, "cancelled"));
    assert!(
        !sink.terminal_enqueued(),
        "a frame dropped on a full channel was not delivered"
    );
    assert_eq!(drain(&mut rx).len(), CHANNEL_CAPACITY);
    // A stale task (channel closed) is in the same position.
    drop(rx);
    sink.emit(terminal("call-1", false, "cancelled"));
    assert!(!sink.terminal_enqueued());
}

#[test]
fn missing_terminal_frame_is_synthesized_from_the_result_until_one_is_enqueued() {
    let (tx, _rx) = mpsc::channel(CHANNEL_CAPACITY);
    let sink = ChannelSink::new(tx);

    // An error result (e.g. "cancelled") synthesizes a failed terminal frame.
    let (id, ok, cancelled, summary) = end_fields(
        &sink
            .missing_terminal_frame("call-1", &ToolOutput::err("cancelled"))
            .unwrap(),
    );
    assert_eq!(id, "call-1");
    assert!(!ok);
    assert!(!cancelled);
    assert_eq!(summary, "failed");

    // A successful result synthesizes a completed one.
    let (id, ok, cancelled, summary) = end_fields(
        &sink
            .missing_terminal_frame("call-2", &ToolOutput::ok("child findings"))
            .unwrap(),
    );
    assert_eq!(id, "call-2");
    assert!(ok);
    assert!(!cancelled);
    assert_eq!(summary, "finished");

    // The child's own frame got through afterwards: nothing is duplicated,
    // whatever the result.
    sink.emit(terminal("call-1", false, "cancelled"));
    assert!(sink
        .missing_terminal_frame("call-1", &ToolOutput::err("cancelled"))
        .is_none());
    assert!(sink
        .missing_terminal_frame("call-2", &ToolOutput::ok("child findings"))
        .is_none());
}

#[test]
fn synthesized_terminal_frame_is_structural_and_worded_like_the_body_exits() {
    let frame = synthesized_terminal_frame("call-7", &ToolOutput::ok("result"));
    assert_eq!(
        end_fields(&frame),
        ("call-7".to_string(), true, false, "finished".to_string())
    );
    let frame = synthesized_terminal_frame("call-7", &ToolOutput::err("turn interrupted"));
    assert_eq!(
        end_fields(&frame),
        ("call-7".to_string(), false, false, "failed".to_string())
    );
    // Must not be shed by the sink it is queued through.
    assert!(!is_droppable(&frame));
    assert_eq!(terminal_summary(&ToolOutput::ok("x")), "finished");
    assert_eq!(terminal_summary(&ToolOutput::err("x")), "failed");
}

#[test]
fn bg_shell_frames_are_structural_even_when_nested_in_subagent_child() {
    let start = SessionEvent::BgShellStart {
        id: "bg-1".into(),
        command: "sleep 2".into(),
        workdir: "/tmp".into(),
        pid: 123,
        output_path: "/tmp/bg-1.log".into(),
        started_at_ms: 100,
    };
    let end = SessionEvent::BgShellEnd {
        id: "bg-1".into(),
        ok: true,
        cancelled: false,
        exit_code: Some(0),
        summary: "done".into(),
        completed_at_ms: 200,
    };
    assert!(!is_droppable(&start));
    assert!(!is_droppable(&end));
    assert!(!is_droppable(&SessionEvent::SubagentChild {
        id: "build-1".into(),
        ev: Box::new(start),
    }));
    assert!(!is_droppable(&SessionEvent::SubagentChild {
        id: "build-1".into(),
        ev: Box::new(end),
    }));
}

#[test]
fn bg_shell_missing_terminal_frame_synthesizes_until_enqueued() {
    let (tx, _rx) = mpsc::channel(CHANNEL_CAPACITY);
    let sink = ChannelSink::new(tx);

    let synth = sink
        .missing_bg_shell_terminal_frame("bg-9", false, true, Some(143), "", 999)
        .expect("synthesized frame before enqueue");
    assert!(!is_droppable(&synth));
    match synth {
        SessionEvent::BgShellEnd {
            id,
            ok,
            cancelled,
            exit_code,
            summary,
            completed_at_ms,
        } => {
            assert_eq!(id, "bg-9");
            assert!(!ok);
            assert!(cancelled);
            assert_eq!(exit_code, Some(143));
            assert_eq!(summary, "cancelled");
            assert_eq!(completed_at_ms, 999);
        }
        other => panic!("expected BgShellEnd, got {other:?}"),
    }

    sink.emit(SessionEvent::BgShellEnd {
        id: "bg-9".into(),
        ok: true,
        cancelled: false,
        exit_code: Some(0),
        summary: "ok".into(),
        completed_at_ms: 1000,
    });
    assert!(sink.terminal_enqueued());
    assert!(sink
        .missing_bg_shell_terminal_frame("bg-9", true, false, Some(0), "ok", 1000)
        .is_none());
}

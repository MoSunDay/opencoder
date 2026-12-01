//! Integration tests for the doom-loop guard itself.
//!
//! The guard keys on the `name:input` signature of every tool call and keeps
//! the most recent `DOOM_THRESHOLD` signatures in a deque across consecutive
//! turns. It is evaluated once per turn, *before* any tool in that turn runs,
//! and fires exactly when the deque holds `DOOM_THRESHOLD` identical entries:
//! the runner emits `SessionEvent::Error("doom-loop: same tool repeated Nx,
//! stopping")`, skips the tool execution, and returns `Err("doom-loop: same
//! tool repeated Nx")` without emitting `Done`.
//!
//! Every fixture below repeats one *identical* `bash` call (`echo ok`, exit 0)
//! so the signature never changes while every call still succeeds. That keeps
//! the per-name tool-failure guard (`max_consecutive_failures`, a different
//! guard that is not under test here) out of the picture and isolates the
//! doom-loop guard.
//!
//! The threshold value 30 is pinned here deliberately: `DOOM_THRESHOLD` is
//! `pub(super)` in the runner and therefore not reachable from integration
//! tests, so these tests double as the executable record of the configured
//! value. Changing the constant requires updating this file in lockstep.

use std::sync::Arc;

use opencoder_core::{resolve_agent, Config};
use opencoder_llm::{tool_call::CompletedToolCall, ChatStream, LlmEvent, MockChatClient};
use opencoder_session::{run, SessionEvent, SessionState};
use serde_json::json;

/// The doom-loop threshold under test (mirrors `runner::event::DOOM_THRESHOLD`).
const DOOM_THRESHOLD: usize = 30;

/// One identical, always-succeeding `bash` call. The `name:input` signature is
/// byte-for-byte the same on every turn; the fixed `id` is irrelevant to the
/// signature and only keeps the fixture minimal.
fn identical_bash_turn() -> LlmEvent {
    LlmEvent::Completed {
        text: String::new(),
        tool_calls: vec![CompletedToolCall {
            id: "c1".into(),
            name: "bash".into(),
            input: json!({ "command": "echo ok" }),
        }],
        usage: None,
    }
}

/// Text-only turn that ends the loop normally.
fn done() -> LlmEvent {
    LlmEvent::Completed {
        text: "done".into(),
        tool_calls: vec![],
        usage: None,
    }
}

/// Config with backoff disabled for fast tests.
fn fast_config() -> Config {
    let mut c = Config {
        model: "mock/test".into(),
        ..Config::default()
    };
    c.tool_guard.backoff_base_ms = 0;
    c.tool_guard.backoff_max_ms = 0;
    c
}

/// Scripted session: `identical_turns` identical `bash` turns followed by one
/// text-only `done` turn. Returns the mock (for `call_count`) and the session.
async fn scripted_session(identical_turns: usize) -> (Arc<MockChatClient>, SessionState) {
    let mut builder = MockChatClient::new();
    for _ in 0..identical_turns {
        builder = builder.push_script(vec![identical_bash_turn()]);
    }
    let mock = Arc::new(builder.push_script(vec![done()]));
    let client: Arc<dyn ChatStream> = mock.clone();
    // NB: must be a *persistent* path (not a dropped `TempDir`) so that real
    // tools like `bash` can `current_dir` into it when they spawn. Matches the
    // `tool_failure_guard` integration test's pattern.
    let dir = tempfile::tempdir().unwrap();
    let agent = resolve_agent("act").unwrap();
    let session = SessionState::new("test-session", agent, fast_config(), client, dir.keep());
    (mock, session)
}

#[tokio::test]
async fn doom_loop_trips_on_30_identical_tool_calls() {
    let (mock, mut s) = scripted_session(DOOM_THRESHOLD).await;

    let mut errors = Vec::new();
    let mut had_done = false;
    let result = run(&mut s, "test".into(), |ev| match ev {
        SessionEvent::Error(msg) => errors.push(msg),
        SessionEvent::Done => had_done = true,
        _ => {}
    })
    .await;

    let err = result.expect_err("doom-loop must make run return Err");
    assert!(
        err.to_string()
            .contains("doom-loop: same tool repeated 30x"),
        "unexpected error: {err:#}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("doom-loop: same tool repeated 30x")),
        "expected a doom-loop Error event, got: {errors:?}"
    );
    assert!(
        !had_done,
        "run must not emit Done when the doom-loop trips; errors = {errors:?}"
    );
    // Exactly 30 identical turns consumed; the trailing `done` turn is never
    // reached because the guard fires before the 30th turn's tool executes.
    assert_eq!(mock.call_count(), 30);
}

#[tokio::test]
async fn below_threshold_identical_tool_calls_do_not_trip() {
    let (mock, mut s) = scripted_session(DOOM_THRESHOLD - 1).await;

    let mut doom_errors = Vec::new();
    let mut had_done = false;
    let result = run(&mut s, "test".into(), |ev| match ev {
        SessionEvent::Error(msg) if msg.contains("doom-loop") => doom_errors.push(msg),
        SessionEvent::Done => had_done = true,
        _ => {}
    })
    .await;

    assert!(
        result.is_ok(),
        "run should succeed below the threshold, got {result:?}"
    );
    assert!(
        had_done,
        "expected a Done event after the final text-only turn"
    );
    assert!(
        doom_errors.is_empty(),
        "doom-loop must not trip below the threshold; got: {doom_errors:?}"
    );
    // 29 identical turns plus the `done` turn were all consumed.
    assert_eq!(mock.call_count(), 30);
}

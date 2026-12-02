//! Regression tests for `runner::compact_step`: the per-request compaction
//! step moved out of `run_loop` verbatim (manual-mode hard-limit gate,
//! no-op under budget that leaves the turn guards alone).

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use opencoder_core::config::CompactionConfig;
use opencoder_core::{Config, Message, resolve_agent};
use opencoder_llm::{ChatStream, MockChatClient};

use super::{TurnGuards, maybe_compact};
use crate::SessionState;
use crate::runner::SessionEvent;

fn session(config: Config) -> SessionState {
    SessionState::new(
        "compact-step",
        resolve_agent("act").unwrap(),
        Config {
            model: "m/g".into(),
            ..config
        },
        Arc::new(MockChatClient::new()) as Arc<dyn ChatStream>,
        std::env::temp_dir(),
    )
}

#[tokio::test]
async fn maybe_compact_manual_mode_aborts_past_the_hard_limit() {
    let mut session = session(Config {
        // A window smaller than even the empty system prompt: the estimate
        // can only be over it.
        context_limit: Some(1),
        compaction: CompactionConfig {
            auto: false,
            ..CompactionConfig::default()
        },
        ..Config::default()
    });
    session
        .messages
        .push(Message::user("u1", "past the window"));
    session.messages.push(Message::assistant("a1"));
    assert!(crate::compaction::exceeds_hard_limit(&session));
    let mut doom = VecDeque::new();
    let mut failures: crate::tool_guard::FailureMap = HashMap::new();
    let mut bash_first: Option<(String, serde_json::Value)> = None;
    let mut events = Vec::new();
    let err = maybe_compact(
        &mut session,
        &HashMap::new(),
        &mut |ev| events.push(ev),
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        crate::compaction::MANUAL_COMPACT_HINT,
        "the hint text is the error"
    );
    assert!(matches!(
        events.last(),
        Some(SessionEvent::Error(m)) if m == crate::compaction::MANUAL_COMPACT_HINT
    ));
}

#[tokio::test]
async fn maybe_compact_is_a_noop_under_budget() {
    let mut session = session(Config::default());
    session.messages.push(Message::user("u1", "first turn"));
    session.messages.push(Message::assistant("a1"));
    session.messages.push(Message::user("u2", "second turn"));
    let mut doom = VecDeque::new();
    let mut failures: crate::tool_guard::FailureMap = HashMap::new();
    let mut bash_first: Option<(String, serde_json::Value)> = None;
    doom.push_back("kept".to_string());
    maybe_compact(
        &mut session,
        &HashMap::new(),
        &mut |_| {},
        &mut TurnGuards::new(&mut doom, &mut failures, &mut bash_first),
    )
    .await
    .unwrap();
    assert_eq!(session.messages.len(), 3, "transcript untouched");
    assert_eq!(doom.len(), 1, "guards untouched without a compaction");
}

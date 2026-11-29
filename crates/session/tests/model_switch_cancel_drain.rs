//! Terminal-exit contract of the run loop: a model pick or a config save
//! handed over while a turn runs is applied before the terminal frame of
//! EVERY exit, so a hard cancel never carries the entry into the next turn
//! (where it would silently overwrite a later idle change with a stale one).
//!
//! The request-boundary half (apply after the completed LLM request) is
//! pinned by `model_switch_mid_turn.rs`. This file covers the cancel exits
//! that never reach another request: the mid-tool-batch hard cancel (a Save
//! or pick during a long tool call, then Esc) and the loop-head cancel. The
//! receipts (`ModelOverrideApplied` / `ConfigReloadApplied`) must precede
//! `Status("interrupted")` and `Done`, the queue must be empty afterwards,
//! and the runtime plus the session row must hold exactly what was queued.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::{resolve_agent, Config, ConfigMode};
use opencoder_llm::{ChatStream, CompletedToolCall, LlmEvent, MockChatClient};
use opencoder_session::{
    pending_model_switches, queue_config_reload, queue_model_switch, run, SessionEvent,
    SessionState,
};
use opencoder_store::{Store, TursoStore};
use tokio_util::sync::CancellationToken;

fn config() -> Config {
    Config {
        model: "m/g".into(),
        ..Config::default()
    }
}

fn saved_config() -> Config {
    Config {
        model: "provider/saved".into(),
        ..Config::default()
    }
}

fn bash_call(cmd: &str) -> LlmEvent {
    LlmEvent::Completed {
        text: String::new(),
        tool_calls: vec![CompletedToolCall {
            id: "bash-1".into(),
            name: "bash".into(),
            input: serde_json::json!({ "command": cmd }),
        }],
        usage: None,
    }
}

fn done() -> LlmEvent {
    LlmEvent::Completed {
        text: "done".into(),
        tool_calls: vec![],
        usage: None,
    }
}

fn position(events: &[SessionEvent], pred: impl Fn(&SessionEvent) -> bool) -> usize {
    events
        .iter()
        .position(pred)
        .unwrap_or_else(|| panic!("expected event present, got {events:?}"))
}

/// The contract: both receipts precede the interrupted status, the status
/// precedes the terminal `Done`, and `Done` is the last frame.
fn assert_receipts_precede_terminal(events: &[SessionEvent]) {
    let pick = position(events, |e| {
        matches!(
            e,
            SessionEvent::ModelOverrideApplied { mode, model, error: None }
                if mode == "act" && model == "provider/picked"
        )
    });
    let reload = position(events, |e| {
        matches!(e, SessionEvent::ConfigReloadApplied { error: None })
    });
    let interrupted = position(
        events,
        |e| matches!(e, SessionEvent::Status(s) if s == "interrupted"),
    );
    assert!(
        pick < interrupted && reload < interrupted,
        "receipts must precede Status(interrupted): {events:?}"
    );
    assert!(
        interrupted + 1 < events.len() && matches!(events.last(), Some(SessionEvent::Done)),
        "Done must be the terminal frame after the status: {events:?}"
    );
}

/// Queue a pick and a config reload, then cancel the run.
fn hand_over_then_cancel(queue: &opencoder_session::ModelSwitchQueue, cancel: &CancellationToken) {
    queue_model_switch(queue, ConfigMode::Act, "provider/picked");
    queue_config_reload(queue, saved_config(), Arc::new(MockChatClient::new()));
    cancel.cancel();
}

async fn assert_applied(
    session: &SessionState,
    store: &dyn Store,
    queue: &opencoder_session::ModelSwitchQueue,
) {
    assert_eq!(
        pending_model_switches(queue),
        0,
        "no entry may survive the cancelled turn"
    );
    assert_eq!(
        session.model_override(ConfigMode::Act),
        Some("provider/picked"),
        "the pick is applied, not discarded"
    );
    assert_eq!(session.config.model, "provider/saved");
    assert_eq!(session.effective_model(), "provider/picked");
    let persisted = store
        .get_session_model_overrides(&session.id)
        .await
        .unwrap()
        .expect("mode-aware row");
    assert_eq!(persisted.act.as_deref(), Some("provider/picked"));
    assert_eq!(
        store
            .get_session(&session.id)
            .await
            .unwrap()
            .unwrap()
            .model
            .as_deref(),
        Some("provider/saved"),
        "the Shared base of the saved config is persisted"
    );
}

/// A Save and a pick land while the bash tool runs (the request already
/// completed, the batch is executing), then Esc. Before the contract the
/// entries survived the cancel and the next turn's first request replayed
/// them over whatever the user changed while idle.
#[tokio::test]
async fn tool_exec_hard_cancel_applies_queued_pick_and_reload_before_done() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![bash_call("sleep 30")])
            .with_default(vec![done()]),
    ) as Arc<dyn ChatStream>;
    let cancel = CancellationToken::new();
    let mut session = SessionState::new(
        "exit-drain-tool-cancel",
        resolve_agent("act").unwrap(),
        config(),
        mock,
        std::env::temp_dir(),
    )
    .with_cancel(cancel.clone())
    .with_store(store.clone());
    let queue = session.model_switch_queue.clone();
    let hand_over_queue = queue.clone();
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();

    let run = tokio::spawn(async move {
        run(&mut session, "go".into(), |ev| {
            if matches!(ev, SessionEvent::ToolStart { .. }) {
                hand_over_then_cancel(&hand_over_queue, &cancel);
            }
            sink.lock().unwrap().push(ev);
        })
        .await
        .unwrap();
        session
    });
    let session = tokio::time::timeout(Duration::from_secs(15), run)
        .await
        .expect("the cancelled run must return promptly")
        .unwrap();

    assert_receipts_precede_terminal(&events.lock().unwrap());
    assert_applied(&session, store.as_ref(), &queue).await;
}

/// The cancel token is already set when the loop is entered: the loop-head
/// exit applies the entries queued before it before its frames.
#[tokio::test]
async fn loop_head_hard_cancel_drains_before_done() {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(MockChatClient::new().with_default(vec![done()])) as Arc<dyn ChatStream>;
    let cancel = CancellationToken::new();
    let mut session = SessionState::new(
        "exit-drain-loop-head",
        resolve_agent("act").unwrap(),
        config(),
        mock,
        std::env::temp_dir(),
    )
    .with_cancel(cancel.clone())
    .with_store(store.clone());
    let queue = session.model_switch_queue.clone();
    hand_over_then_cancel(&queue, &cancel);
    let mut events: Vec<SessionEvent> = Vec::new();

    run(&mut session, "go".into(), |ev| events.push(ev))
        .await
        .unwrap();

    assert_receipts_precede_terminal(&events);
    // The effective model moved from the config default to the pick, so the
    // pick's own `ModelSwitch` precedes its receipt.
    let switch = position(
        &events,
        |e| matches!(e, SessionEvent::ModelSwitch(m) if m == "picked"),
    );
    assert!(
        switch
            < position(&events, |e| matches!(
                e,
                SessionEvent::ModelOverrideApplied { .. }
            )),
        "{events:?}"
    );
    assert_applied(&session, store.as_ref(), &queue).await;
}

//! Terminal-exit contract at the run-loop level (see `run_loop`'s doc):
//! queued round-boundary changes apply before every terminal frame. The
//! cancel exits reachable through the public `run` entry are pinned by
//! `crates/session/tests/model_switch_cancel_drain.rs`; these cover the exits
//! that need the loop directly — the mid-steer-batch hard cancel (and its
//! unpromote recovery), the drain-mode idle `Done`, and the tool-failure
//! guard `Error` — so no exit carries an entry into the next turn.

use std::collections::HashMap;
use std::sync::Arc;

use opencoder_core::{Config, ConfigMode};
use opencoder_llm::{ChatStream, CompletedToolCall, LlmEvent, MockChatClient};
use opencoder_store::Delivery;
use tokio_util::sync::CancellationToken;

use super::run_loop;
use super::test_fixtures::make_session;
use crate::model_switch::{
    pending_model_switches, queue_config_reload, queue_model_switch, ModelSwitchQueue,
};
use crate::{SessionEvent, SessionState};

fn position(events: &[SessionEvent], pred: impl Fn(&SessionEvent) -> bool) -> usize {
    events
        .iter()
        .position(pred)
        .unwrap_or_else(|| panic!("expected event present, got {events:?}"))
}

fn hand_over(queue: &ModelSwitchQueue) {
    queue_model_switch(queue, ConfigMode::Act, "provider/picked");
    queue_config_reload(
        queue,
        Config {
            model: "provider/saved".into(),
            ..Config::default()
        },
        Arc::new(MockChatClient::new()),
    );
}

/// Both receipts precede the exit's terminal frame (`Status("interrupted")`
/// on the cancel exits, `Error` on the guard exit), which is the last frame.
fn assert_receipts_precede_terminal(
    events: &[SessionEvent],
    terminal: impl Fn(&SessionEvent) -> bool,
) {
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
    let at = position(events, |e| terminal(e));
    assert!(
        pick < at && reload < at,
        "receipts must precede the terminal frame: {events:?}"
    );
    let last = events.len() - 1;
    assert!(
        events[at..]
            .iter()
            .all(|e| terminal(e) || matches!(e, SessionEvent::Done)),
        "nothing but terminal frames may follow: {events:?}"
    );
    assert!(last >= at, "{events:?}");
}

fn assert_applied(session: &SessionState, queue: &ModelSwitchQueue) {
    assert_eq!(pending_model_switches(queue), 0, "queue drained");
    assert_eq!(
        session.model_override(ConfigMode::Act),
        Some("provider/picked")
    );
    assert_eq!(session.config.model, "provider/saved");
}

/// Mid-steer-batch hard cancel: the Save and the pick land while the batch
/// is absorbed, Esc fires on the first consumed item. The second item still
/// goes back to pending (the existing recovery), and the queued changes are
/// applied before `Status("interrupted")` / `Done`.
#[tokio::test]
async fn steer_batch_hard_cancel_applies_queued_changes_before_terminal_frames() {
    let (mut session, store) = make_session("exit-drain-steer-cancel").await;
    crate::control_cmd::apply(
        &mut session,
        &crate::control_cmd::ControlCmd::SwitchAgent("plan".into()),
        &mut |_| {},
    )
    .await
    .unwrap();
    for (i, p) in ["hello", "/act"].iter().enumerate() {
        store
            .admit_input(&opencoder_store::SessionInput {
                seq: None,
                id: format!("s-{i}"),
                session_id: session.id.clone(),
                delivery: Delivery::Steer,
                prompt: (*p).into(),
                images: vec![],
                admitted_seq: 0,
                promoted_seq: None,
                display_text: None,
            })
            .await
            .unwrap();
    }
    let hard = CancellationToken::new();
    session.cancel = Some(hard.clone());
    let queue = session.model_switch_queue.clone();
    let mut events: Vec<SessionEvent> = Vec::new();
    {
        let token = hard.clone();
        let mut on_event = |e: SessionEvent| {
            if matches!(e, SessionEvent::SteerConsumed { .. }) {
                hand_over(&queue);
                token.cancel();
            }
            events.push(e);
        };
        run_loop(&mut session, &HashMap::new(), &mut on_event, false)
            .await
            .unwrap();
    }

    assert_receipts_precede_terminal(
        &events,
        |e| matches!(e, SessionEvent::Status(s) if s == "interrupted"),
    );
    assert_applied(&session, &queue);
    assert_eq!(session.agent.name, "plan", "mode must not switch");
    let pending = store
        .pending_inputs(&session.id, Delivery::Steer)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1, "the second steer stays pending");
    assert_eq!(pending[0].prompt, "/act");
    assert!(
        pending[0].promoted_seq.is_none(),
        "unpromoted for the next run"
    );
}

/// Drain mode with nothing to consume goes idle without an LLM call: the
/// entries queued before the loop apply before that `Done`.
#[tokio::test]
async fn drain_mode_idle_done_applies_queued_changes_before_done() {
    let (mut session, _store) = make_session("exit-drain-idle").await;
    session
        .messages
        .push(opencoder_core::Message::assistant("asst-1"));
    let queue = session.model_switch_queue.clone();
    hand_over(&queue);
    let mut events: Vec<SessionEvent> = Vec::new();

    run_loop(&mut session, &HashMap::new(), &mut |e| events.push(e), true)
        .await
        .unwrap();

    assert_receipts_precede_terminal(&events, |e| matches!(e, SessionEvent::Done));
    assert_applied(&session, &queue);
}

/// Tool-failure guard: a Save and a pick land while the failing tool runs;
/// the guard applies them before its `Error` and the failed run carries
/// nothing forward.
#[tokio::test]
async fn tool_failure_guard_error_applies_queued_pick_before_error() {
    let mock = Arc::new(MockChatClient::new().push_script(vec![LlmEvent::Completed {
        text: String::new(),
        tool_calls: vec![CompletedToolCall {
            id: "c1".into(),
            name: "bash".into(),
            input: serde_json::json!({ "command": "true" }),
        }],
        usage: None,
    }])) as Arc<dyn ChatStream>;
    let (mut session, _store) = make_session("exit-drain-guard").await;
    // An empty registry fails the tool; the lowest threshold trips on it.
    session.client = mock;
    session.config.tool_guard.max_consecutive_failures = 1;
    session.config.tool_guard.backoff_base_ms = 0;
    session.config.tool_guard.backoff_max_ms = 0;
    let queue = session.model_switch_queue.clone();
    let mut events: Vec<SessionEvent> = Vec::new();
    let result = {
        let mut on_event = |e: SessionEvent| {
            if matches!(e, SessionEvent::ToolStart { .. }) {
                hand_over(&queue);
            }
            events.push(e);
        };
        run_loop(&mut session, &HashMap::new(), &mut on_event, false).await
    };

    assert!(result.is_err(), "the guard aborts the run");
    assert_receipts_precede_terminal(
        &events,
        |e| matches!(e, SessionEvent::Error(msg) if msg.contains("tool-failure")),
    );
    assert_applied(&session, &queue);
}

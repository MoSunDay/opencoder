//! Regression for the second round boundary: a `/model` pick queued while a
//! TOOL executes (the most common moment for a mid-turn pick — the previous
//! request already completed, the next one has not started) must apply before
//! that next request, not a full round later. Pinned by the runner loop: one
//! drain point right after the in-flight request completes, a second one at
//! the loop top after tool execution, both before `LlmRoundStart` of the
//! request that uses the pick. Picks queued while a request streams are
//! covered by `model_switch_mid_turn.rs`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use opencoder_core::{resolve_agent, Config, ConfigMode, Tool, ToolArc, ToolContext, ToolOutput};
use opencoder_llm::{ChatStream, CompletedToolCall, LlmEvent, MockChatClient, Usage};
use opencoder_session::runner::run_with_registry;
use opencoder_session::{queue_model_switch, SessionEvent, SessionState};
use serde_json::{json, Value};
use tokio::sync::Notify;

fn config() -> Config {
    Config {
        model: "provider/before".into(),
        ..Config::default()
    }
}

fn usage() -> Usage {
    Usage {
        input_tokens: 5,
        output_tokens: 5,
        total_tokens: 10,
        ..Default::default()
    }
}

/// A tool whose `execute` announces itself on `started`, then blocks on
/// `gate` — the stand-in for a long bash run or subagent, i.e. exactly the
/// window where the old loop never drained the model switch queue.
struct GatedTool {
    started: Arc<Notify>,
    gate: Arc<Notify>,
}

#[async_trait]
impl Tool for GatedTool {
    fn name(&self) -> &str {
        "gate"
    }
    fn description(&self) -> &str {
        "blocks until released"
    }
    fn parameters(&self) -> Value {
        json!({})
    }
    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
        self.started.notify_one();
        tokio::time::timeout(Duration::from_secs(10), self.gate.notified())
            .await
            .expect("the tool was never released");
        Ok(ToolOutput {
            content: "released".into(),
            is_error: false,
            images: Vec::new(),
        })
    }
}

/// Round 1 asks for the gated tool, round 2 finishes the turn.
fn client() -> Arc<MockChatClient> {
    Arc::new(
        MockChatClient::new()
            .push_script(vec![LlmEvent::Completed {
                text: String::new(),
                tool_calls: vec![CompletedToolCall {
                    id: "gate-1".into(),
                    name: "gate".into(),
                    input: json!({}),
                }],
                usage: Some(usage()),
            }])
            .push_script(vec![LlmEvent::Completed {
                text: "done".into(),
                tool_calls: vec![],
                usage: Some(usage()),
            }]),
    )
}

fn position(events: &[SessionEvent], pred: impl Fn(&SessionEvent) -> bool) -> usize {
    events
        .iter()
        .position(pred)
        .expect("expected event present")
}

#[tokio::test]
async fn pick_queued_during_tool_execution_applies_before_the_next_request() {
    let started = Arc::new(Notify::new());
    let gate = Arc::new(Notify::new());
    let tool = Arc::new(GatedTool {
        started: started.clone(),
        gate: gate.clone(),
    });
    let mut registry: HashMap<String, ToolArc> = HashMap::new();
    registry.insert("gate".to_string(), tool as ToolArc);

    let mock = client();
    let dir = tempfile::tempdir().unwrap();
    let mut session = SessionState::new(
        "tool-phase-model-pick",
        resolve_agent("act").unwrap(),
        config(),
        mock.clone() as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    );
    let queue = session.model_switch_queue.clone();
    let events: Arc<std::sync::Mutex<Vec<SessionEvent>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = events.clone();

    let run_task = tokio::spawn(async move {
        run_with_registry(
            &mut session,
            "run the gate tool".into(),
            Vec::new(),
            &registry,
            move |event: SessionEvent| sink.lock().unwrap().push(event),
        )
        .await
        .unwrap();
        session
    });

    // The pick lands while the TOOL executes: the first request is already
    // over, the second has not started.
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the tool never started");
    queue_model_switch(&queue, ConfigMode::Act, "provider/after");
    gate.notify_one();

    let session = run_task.await.unwrap();
    let events = Arc::try_unwrap(events).unwrap().into_inner().unwrap();

    // The next request — the same turn's second round — already uses the pick.
    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "tool round then final answer");
    assert_eq!(
        requests[0].model, "provider/before",
        "the request that was in flight when the pick arrived kept its model"
    );
    assert_eq!(
        requests[1].model, "provider/after",
        "the pick queued during tool execution applies before the next request"
    );

    // The verdict is reported inside the tool window: after the first
    // round's ToolEnd and before the second LlmRoundStart.
    let first_round = position(&events, |e| matches!(e, SessionEvent::LlmRoundStart { .. }));
    let tool_start = position(
        &events,
        |e| matches!(e, SessionEvent::ToolStart { name, .. } if name == "gate"),
    );
    let tool_end = position(
        &events,
        |e| matches!(e, SessionEvent::ToolEnd { name, is_error: false, .. } if name == "gate"),
    );
    let second_round = events
        .iter()
        .rposition(|e| matches!(e, SessionEvent::LlmRoundStart { .. }))
        .unwrap();
    let switch = position(
        &events,
        |e| matches!(e, SessionEvent::ModelSwitch(m) if m == "after"),
    );
    let applied = position(&events, |e| {
        matches!(
            e,
            SessionEvent::ModelOverrideApplied { mode, model, error: None }
                if mode == "act" && model == "provider/after"
        )
    });
    assert!(
        first_round < tool_start && tool_start < tool_end,
        "the tool ran inside the first round: {events:?}"
    );
    assert!(
        tool_end < applied && applied < second_round,
        "the pick is announced after the tool and before the next request: {events:?}"
    );
    assert!(
        switch + 1 == applied,
        "ModelSwitch precedes its pick: {events:?}"
    );

    // Runtime state is consistent with the requests above.
    assert_eq!(session.effective_model(), "provider/after");
    assert_eq!(
        session.model_override(ConfigMode::Act),
        Some("provider/after")
    );
    assert_eq!(
        opencoder_session::pending_model_switches(&queue),
        0,
        "the runner drained the queue"
    );
    let assistant_models: Vec<Option<String>> = session
        .messages
        .iter()
        .filter(|message| message.role == opencoder_core::Role::Assistant)
        .map(|message| message.model.clone())
        .collect();
    assert_eq!(
        assistant_models,
        vec![Some("before".to_string()), Some("after".to_string())],
        "each assistant message records the model that produced it"
    );
}

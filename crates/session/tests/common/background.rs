//! Shared harness for the background-subagent integration suites.
//!
//! Consumed by `background_subagent_delivery.rs` (delivery contract) and
//! `background_subagent_cancel.rs` (cancel / interrupt paths): the scripted
//! parent/child stream, the blocking gate tool, and the cancel-path runner
//! plus frame inspectors, so both test files stay within the per-file line
//! budget without duplicating fixtures.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use opencoder_core::{
    resolve_agent, Config, Message, Role, Tool, ToolArc, ToolContext, ToolOutput,
};
use opencoder_llm::{ChatRequest, ChatStream, CompletedToolCall, LlmEvent, Usage};
use opencoder_session::{
    fire_child_cancel, fire_turn_cancel, run_with_registry, SessionEvent, SessionState,
};
use opencoder_store::{Store, SubagentTaskRecord, TursoStore};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

/// Marker the child's prompt starts with: the stream routes on it.
pub const CHILD_PROMPT: &str = "CHILD: walk through the gate";
/// What the child reports back once its gate opened.
pub const CHILD_FINDINGS: &str = "child findings: the gate opened";

/// The child's only tool: blocks until the test releases it, so the parent
/// provably reaches its idle boundary while the child is still running.
/// `entered` flips to `true` once `execute` is entered so interrupt tests
/// synchronize on the child actually blocking in `gate` rather than still
/// running DB setup or its first LLM round.
pub struct Gate {
    pub release: Arc<Notify>,
    pub entered: Arc<AtomicBool>,
}

pub fn gate_tool(release: Arc<Notify>) -> (ToolArc, Arc<AtomicBool>) {
    let entered = Arc::new(AtomicBool::new(false));
    let tool = Arc::new(Gate {
        release,
        entered: entered.clone(),
    }) as ToolArc;
    (tool, entered)
}

#[async_trait]
impl Tool for Gate {
    fn name(&self) -> &str {
        "gate"
    }
    fn description(&self) -> &str {
        "blocks until released, then reports success"
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
        self.entered.store(true, Ordering::SeqCst);
        self.release.notified().await;
        Ok(ToolOutput::ok("gate opened"))
    }
}

/// Scripts parent and child separately: a request whose first user message
/// carries the child marker belongs to the child. Every request is recorded
/// so the test can inspect what the model was shown.
pub struct Scripted {
    pub requests: Mutex<Vec<ChatRequest>>,
    pub parent_calls: AtomicUsize,
    pub child_calls: AtomicUsize,
    /// The child's turns after the first (gate) one: `false` reports the
    /// findings and finishes; `true` goes back to the gate, i.e. a child
    /// that absorbs an interrupt and keeps working (stays wedged).
    pub child_blocks_again: bool,
    /// `true` fails every child request at the provider boundary: the child
    /// run ends in a hard error and its task row goes `Failed`, so a suite
    /// can pin that a failed detached child is still delivered to the parent.
    pub child_fails: bool,
}

pub fn usage() -> Usage {
    Usage {
        input_tokens: 5,
        output_tokens: 5,
        total_tokens: 10,
        ..Default::default()
    }
}

pub fn tool_turn(id: &str, name: &str, input: Value) -> LlmEvent {
    LlmEvent::Completed {
        text: String::new(),
        tool_calls: vec![CompletedToolCall {
            id: id.into(),
            name: name.into(),
            input,
        }],
        usage: Some(usage()),
    }
}

pub fn text_done(text: &str) -> LlmEvent {
    LlmEvent::Completed {
        text: text.into(),
        tool_calls: vec![],
        usage: Some(usage()),
    }
}

pub fn request_text(req: &ChatRequest) -> String {
    req.messages
        .iter()
        .map(Message::text)
        .collect::<Vec<_>>()
        .join("\n")
}

impl ChatStream for Scripted {
    fn chat_stream(&self, req: ChatRequest) -> Result<mpsc::Receiver<LlmEvent>> {
        let is_child = req
            .messages
            .iter()
            .find(|m| m.role == Role::User)
            .is_some_and(|m| m.text().starts_with(CHILD_PROMPT));
        let calls = if is_child {
            &self.child_calls
        } else {
            &self.parent_calls
        };
        let n = calls.fetch_add(1, Ordering::SeqCst);
        self.requests.lock().unwrap().push(req);
        if is_child && self.child_fails {
            return Err(anyhow::anyhow!("child model unavailable"));
        }
        let events: Vec<LlmEvent> = match (is_child, n) {
            (true, 0) => vec![tool_turn("gate-1", "gate", json!({}))],
            (true, _) if self.child_blocks_again => vec![tool_turn("gate-2", "gate", json!({}))],
            // Streamed report: the delta is what the parent's sink forwards.
            (true, _) => vec![
                LlmEvent::TextDelta(CHILD_FINDINGS.into()),
                text_done(CHILD_FINDINGS),
            ],
            (false, 0) => vec![tool_turn(
                "task-1",
                "task",
                json!({"prompt": CHILD_PROMPT, "subagent_type": "explore", "background": true}),
            )],
            (false, 1) => vec![text_done("parent: dispatched, moving on")],
            (false, _) => vec![text_done("parent: final answer")],
        };
        let (tx, rx) = mpsc::channel(128);
        tokio::spawn(async move {
            for ev in events {
                let _ = tx.send(ev).await;
            }
        });
        Ok(rx)
    }
}

pub fn config() -> Config {
    Config {
        model: "m/g".into(),
        task_timeout_secs: Some(30),
        ..Config::default()
    }
}

/// Same, with a short grace window: a child that ignores its turn interrupt
/// and stays wedged is force-cancelled after 1s instead of the default 15s.
pub fn wedged_child_config() -> Config {
    Config {
        subagent_drain_secs: Some(1),
        ..config()
    }
}

pub fn find_status(events: &[SessionEvent], needle: &str) -> Option<usize> {
    events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::Status(s) if s == needle))
}

// ---- Cancel paths: the child is stopped while the parent is parked ----

/// The `task` call id the parent script dispatches with.
pub const TASK_CALL_ID: &str = "task-1";

/// Which interrupt fires once the child registered itself and the parent
/// parked on the background wait.
#[derive(Clone, Copy)]
pub enum Interrupt {
    /// The UI's cancel button on the subagent row: the child's own hard
    /// token (`subagent_cancel_flash` in the TUI calls exactly this).
    ChildCancel,
    /// The parent's turn-level interrupt (`>` steer without a hard abort).
    TurnCancel,
}

/// Poll `ready` every 10ms until it holds (bounded by the test's timeout).
pub async fn wait_until(mut ready: impl FnMut() -> bool) {
    while !ready() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub fn parked_on_background_wait(events: &[SessionEvent]) -> bool {
    events.iter().any(
        |ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("waiting for 1 background")),
    )
}

/// Dispatch a background `task`, fire `interrupt` from its own task once the
/// child is registered and the parent parked, and return the run's frames,
/// the transcript, the task rows and the parent's hard-cancel token. The gate
/// is never released: only the interrupt can end the child.
pub async fn run_interrupted_background(
    config: Config,
    child_blocks_again: bool,
    interrupt: Interrupt,
) -> (
    Vec<SessionEvent>,
    Vec<Message>,
    Vec<SubagentTaskRecord>,
    CancellationToken,
) {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock = Arc::new(Scripted {
        requests: Mutex::new(Vec::new()),
        parent_calls: AtomicUsize::new(0),
        child_calls: AtomicUsize::new(0),
        child_blocks_again,
        child_fails: false,
    });
    let mut registry: HashMap<String, ToolArc> = opencoder_session::tools::registry();
    let (gate, gate_entered) = gate_tool(Arc::new(Notify::new()));
    registry.insert("gate".into(), gate);

    let cancel = CancellationToken::new();
    let mut session = SessionState::new(
        "bg-cancel",
        resolve_agent("act").unwrap(),
        config,
        mock as Arc<dyn ChatStream>,
        std::env::temp_dir(),
    )
    .with_store(store.clone())
    .with_cancel(cancel.clone());
    let session_id = session.id.clone();
    // Handles the interrupt needs, cloned off the session before the run
    // borrows it (the registry the UI fires, the parent's turn token).
    let child_cancels = session.child_cancels.clone();
    let child_turn_cancels = session.child_turn_cancels.clone();
    let turn_cancel = session.turn_cancel.clone().unwrap();

    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_for_run = events.clone();
    let events_for_firer = events.clone();
    let firer = tokio::spawn(async move {
        // Wait until the child registered its tokens AND actually entered the
        // blocking `gate` tool: registration happens before DB setup and the
        // child's first LLM round, so firing `TurnCancel` earlier can interrupt
        // that LLM round instead of `gate` (never emitting `ToolEnd`).
        wait_until(|| {
            let registered = match interrupt {
                Interrupt::ChildCancel => child_cancels.lock().unwrap().contains_key(TASK_CALL_ID),
                Interrupt::TurnCancel => child_turn_cancels
                    .lock()
                    .unwrap()
                    .contains_key(TASK_CALL_ID),
            };
            registered && gate_entered.load(Ordering::SeqCst)
        })
        .await;
        // Let the parent park first so the interrupt lands on the background
        // wait rather than on the parent's own "moving on" turn.
        wait_until(|| parked_on_background_wait(&events_for_firer.lock().unwrap())).await;
        match interrupt {
            Interrupt::ChildCancel => assert!(
                fire_child_cancel(&child_cancels, TASK_CALL_ID),
                "the child must be registered when its cancel button fires"
            ),
            Interrupt::TurnCancel => fire_turn_cancel(&turn_cancel),
        }
    });

    let result = tokio::time::timeout(
        Duration::from_secs(30),
        run_with_registry(
            &mut session,
            "go".into(),
            Vec::new(),
            &registry,
            move |ev| events_for_run.lock().unwrap().push(ev),
        ),
    )
    .await;
    firer.await.unwrap();
    assert!(result.is_ok(), "run did not finish within 30s");
    assert!(result.unwrap().is_ok(), "run returned an error");
    let tasks = store.list_subagent_tasks(&session_id).await.unwrap();
    let events = events.lock().unwrap().clone();
    (events, session.messages.clone(), tasks, cancel)
}

/// `(ok, cancelled, summary)` of every top-level `SubagentEnd` for `id`.
pub fn terminal_frames(events: &[SessionEvent], id: &str) -> Vec<(bool, bool, String)> {
    events
        .iter()
        .filter_map(|ev| match ev {
            SessionEvent::SubagentEnd {
                id: frame_id,
                ok,
                cancelled,
                summary,
            } if frame_id == id => Some((*ok, *cancelled, summary.clone())),
            _ => None,
        })
        .collect()
}

/// Bodies of the synthetic notifications recorded in the transcript, in
/// order. A notification is identified by its synthetic flag and its display
/// header (the body is the child's result text alone, so it carries nothing
/// to recognize it by).
pub fn notification_bodies(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m.synthetic && m.display.as_deref().is_some_and(is_notification_header))
        .map(Message::text)
        .collect()
}

/// Whether `display` is the header `bg_wait::notification` gives every
/// injected result ("background subagent <id> finished").
pub fn is_notification_header(display: &str) -> bool {
    display.starts_with("background subagent ") && display.ends_with(" finished")
}

/// Assert the delivery contract for a cancelled child: its terminal frame
/// precedes the injection announcement, the parent's `Done` follows the
/// injection and is the last frame (exactly one top-level `Done`; a child's
/// `Done` is nested in `SubagentChild` and does not count).
pub fn assert_terminal_frame_then_injection_then_done(events: &[SessionEvent]) {
    let end = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::SubagentEnd { .. }))
        .expect("the child's terminal frame must reach the parent");
    let injected = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::Status(s) if s.starts_with("background subagent ") && s.ends_with(" finished")))
        .expect("the injected result must be announced");
    let done = events
        .iter()
        .position(|ev| matches!(ev, SessionEvent::Done))
        .expect("the run must emit Done");
    assert!(
        end < injected,
        "the terminal frame precedes the injection: {end} vs {injected}"
    );
    assert!(
        injected < done,
        "Done follows the injection: {injected} vs {done}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|ev| matches!(ev, SessionEvent::Done))
            .count(),
        1,
        "exactly one terminal frame"
    );
    assert!(
        matches!(events.last(), Some(SessionEvent::Done)),
        "Done is the last frame, got {:?}",
        events.last()
    );
}

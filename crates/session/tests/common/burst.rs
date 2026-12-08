//! Shared harness for the serial-delivery suites: a routing client whose
//! children can be held behind a gate until the test opens it, plus a
//! blocking tool the parent can be stuck in while a burst of background
//! results lands. Both let a test make several detached subagents report
//! "at once", deterministically, which is what the one-result-per-round
//! delivery contract is about.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use opencoder_core::{Message, Role, Tool, ToolArc, ToolContext, ToolOutput};
use opencoder_llm::{ChatRequest, ChatStream, CompletedToolCall, LlmEvent};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify, Semaphore};

use super::background::{is_notification_header, text_done};

/// Marker every child prompt starts with; the text after it names the job.
pub const JOB_PREFIX: &str = "job ";

/// What a child reports back for `job`.
pub fn child_result(job: &str) -> String {
    format!("result: {job}")
}

/// The parent's script, keyed on the parent's call index (0 = first turn).
pub type ParentScript = fn(usize) -> Vec<LlmEvent>;

/// A completed model turn issuing several tool calls in one response.
pub fn batch(calls: Vec<CompletedToolCall>) -> LlmEvent {
    LlmEvent::Completed {
        text: String::new(),
        tool_calls: calls,
        usage: None,
    }
}

/// A `task` call for `job`; `background` is omitted when `None`, so the
/// harness default applies (inline: the batch is awaited). Pass `Some(true)`
/// to detach the child -- the only way a burst of background results can
/// land.
pub fn task_call(id: &str, job: &str, background: Option<bool>) -> CompletedToolCall {
    let mut input = json!({"prompt": format!("{JOB_PREFIX}{job}"), "subagent_type": "explore"});
    if let Some(flag) = background {
        input["background"] = Value::Bool(flag);
    }
    CompletedToolCall {
        id: id.into(),
        name: "task".into(),
        input,
    }
}

/// Routes requests between parent and children on the child marker and
/// scripts each side. A child answers its result once the gate has a
/// permit for it; the parent follows `parent`. Every request is recorded.
pub struct Burst {
    pub requests: Mutex<Vec<ChatRequest>>,
    pub parent_calls: AtomicUsize,
    pub child_calls: AtomicUsize,
    /// Permits gate the children's model turns: a child's stream yields
    /// nothing until a permit is available, so the test decides when the
    /// burst reports. Pre-add permits for children that should run freely.
    pub gate: Arc<Semaphore>,
    pub parent: ParentScript,
}

impl Burst {
    pub fn new(parent: ParentScript, open_permits: usize) -> Self {
        Burst {
            requests: Mutex::new(Vec::new()),
            parent_calls: AtomicUsize::new(0),
            child_calls: AtomicUsize::new(0),
            gate: Arc::new(Semaphore::new(open_permits)),
            parent,
        }
    }

    pub fn snapshot_requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

/// Whether `req` belongs to a child (its first user message carries the
/// job marker) or to the parent.
pub fn is_child_request(req: &ChatRequest) -> bool {
    req.messages
        .iter()
        .find(|m| m.role == Role::User)
        .is_some_and(|m| m.text().starts_with(JOB_PREFIX))
}

impl ChatStream for Burst {
    fn chat_stream(&self, req: ChatRequest) -> Result<mpsc::Receiver<LlmEvent>> {
        let is_child = is_child_request(&req);
        let calls = if is_child {
            &self.child_calls
        } else {
            &self.parent_calls
        };
        let n = calls.fetch_add(1, Ordering::SeqCst);
        let job = req
            .messages
            .iter()
            .find(|m| m.role == Role::User)
            .and_then(|m| m.text().strip_prefix(JOB_PREFIX).map(str::to_string))
            .unwrap_or_default();
        self.requests.lock().unwrap().push(req);
        let events = if is_child {
            vec![text_done(&child_result(&job))]
        } else {
            (self.parent)(n)
        };
        let gate = self.gate.clone();
        let (tx, rx) = mpsc::channel(128);
        tokio::spawn(async move {
            if is_child {
                // Held until the test opens the gate (or at once when a
                // permit is already there).
                let _permit = gate.acquire().await;
            }
            for ev in events {
                tokio::task::yield_now().await;
                if tx.send(ev).await.is_err() {
                    break;
                }
            }
        });
        Ok(rx)
    }
}

/// Every model-visible character of `req`: text blocks, tool-call inputs
/// and tool results joined. `Message::text()` skips the tool blocks, which
/// is exactly where a batch's inline results and the detached-call notices
/// live.
pub fn full_text(req: &ChatRequest) -> String {
    req.messages
        .iter()
        .map(Message::estimate_chars)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The parent's requests, in order (children's dropped).
pub fn parent_requests(requests: &[ChatRequest]) -> Vec<ChatRequest> {
    requests
        .iter()
        .filter(|r| !is_child_request(r))
        .cloned()
        .collect()
}

/// Notifications (synthetic user messages carrying a detached child's
/// result) each parent request carries. They accumulate in the transcript,
/// so the counts read as a running total over the rounds. A notification is
/// recognized by its synthetic flag and display header: its body is the
/// child's result text alone.
pub fn notification_counts(parent: &[ChatRequest]) -> Vec<usize> {
    parent
        .iter()
        .map(|r| {
            r.messages
                .iter()
                .filter(|m| m.synthetic && m.display.as_deref().is_some_and(is_notification_header))
                .count()
        })
        .collect()
}

/// The parent's tool: blocks until the test releases it, so a burst can
/// land on the background channel while the parent is stuck in a tool call.
pub struct Hold {
    pub release: Arc<Notify>,
}

#[async_trait]
impl Tool for Hold {
    fn name(&self) -> &str {
        "hold"
    }
    fn description(&self) -> &str {
        "blocks until released, then reports success"
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
        self.release.notified().await;
        Ok(ToolOutput::ok("hold released"))
    }
}

/// Register the blocking tool (released through `release`) next to the
/// built-in ones.
pub fn registry_with_hold(release: Arc<Notify>) -> std::collections::HashMap<String, ToolArc> {
    let mut registry: std::collections::HashMap<String, ToolArc> =
        opencoder_session::tools::registry();
    registry.insert("hold".into(), Arc::new(Hold { release }) as ToolArc);
    registry
}

/// Whether `status` is the announcement of an injected result (one per
/// delivered background result).
pub fn is_injection_status(status: &str) -> bool {
    status.starts_with("background subagent ") && status.ends_with(" finished")
}

/// Positions of the injection announcements in the parent's stream.
pub fn injection_positions(events: &[opencoder_session::SessionEvent]) -> Vec<usize> {
    use opencoder_session::SessionEvent;
    events
        .iter()
        .enumerate()
        .filter(|(_, ev)| matches!(ev, SessionEvent::Status(s) if is_injection_status(s)))
        .map(|(i, _)| i)
        .collect()
}

/// Position of the terminal frame of the task `id` (the tool-call id).
pub fn end_position(events: &[opencoder_session::SessionEvent], id: &str) -> Option<usize> {
    use opencoder_session::SessionEvent;
    events.iter().position(|ev| {
        matches!(
            ev,
            SessionEvent::SubagentEnd {
                id: frame_id,
                ..
            } if frame_id == id
        )
    })
}

/// Positions of the lifecycle frames in the parent's stream: where each
/// `SubagentStart` / `SubagentEnd` landed, to assert overlap and order.
pub fn lifecycle_positions(events: &[opencoder_session::SessionEvent]) -> (Vec<usize>, Vec<usize>) {
    use opencoder_session::SessionEvent;
    let positions = |is_start: bool| -> Vec<usize> {
        events
            .iter()
            .enumerate()
            .filter(|(_, ev)| {
                if is_start {
                    matches!(ev, SessionEvent::SubagentStart { .. })
                } else {
                    matches!(ev, SessionEvent::SubagentEnd { .. })
                }
            })
            .map(|(i, _)| i)
            .collect()
    };
    (positions(true), positions(false))
}

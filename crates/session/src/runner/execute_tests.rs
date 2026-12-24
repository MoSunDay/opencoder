//! Unit tests for [`super`] (tool-call execution), split out of the
//! source file to respect its line budget.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;

use super::*;
use crate::SessionEvent;
use opencoder_core::{resolve_agent, Config, Tool, ToolContext, ToolOutput};
use opencoder_llm::{ChatStream, MockChatClient};
use tokio_util::sync::CancellationToken;

/// A tool whose `execute` future never resolves, to exercise the timeout
/// safety net without depending on a real long-running tool.
struct HangingTool;

#[async_trait]
impl Tool for HangingTool {
    fn name(&self) -> &str {
        "hang"
    }
    fn description(&self) -> &str {
        "never resolves"
    }
    fn parameters(&self) -> serde_json::Value {
        json!({})
    }
    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &ToolContext,
    ) -> anyhow::Result<ToolOutput> {
        std::future::pending::<()>().await;
        unreachable!()
    }
}

/// A tool that resolves instantly, to confirm the timeout does not trip
/// for well-behaved tools.
struct FastTool;

#[async_trait]
impl Tool for FastTool {
    fn name(&self) -> &str {
        "fast"
    }
    fn description(&self) -> &str {
        "resolves immediately"
    }
    fn parameters(&self) -> serde_json::Value {
        json!({})
    }
    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &ToolContext,
    ) -> anyhow::Result<ToolOutput> {
        Ok(ToolOutput::ok("done"))
    }
}

fn make_session() -> SessionState {
    SessionState::new(
        "sess-test",
        resolve_agent("act").unwrap(),
        Config::default(),
        Arc::new(MockChatClient::new()) as Arc<dyn ChatStream>,
        std::env::temp_dir().join("opencer-execute-tests"),
    )
}

#[tokio::test]
async fn hung_tool_returns_timeout_error() {
    let session = make_session();
    let registry: HashMap<String, ToolArc> =
        [("hang".to_string(), Arc::new(HangingTool) as ToolArc)]
            .into_iter()
            .collect();
    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));
    let tc = CompletedToolCall {
        id: "tc-1".into(),
        name: "hang".into(),
        input: json!({}),
    };
    let out = execute_call_with_timeout(
        &tc,
        &session,
        &registry,
        &sink,
        Some(Duration::from_millis(50)),
    )
    .await;
    assert!(out.is_error);
    assert!(
        out.content.contains("timed out"),
        "expected timeout message, got: {}",
        out.content
    );
}

#[tokio::test]
async fn fast_tool_is_unaffected_by_timeout() {
    let session = make_session();
    let registry: HashMap<String, ToolArc> = [("fast".to_string(), Arc::new(FastTool) as ToolArc)]
        .into_iter()
        .collect();
    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));
    let tc = CompletedToolCall {
        id: "tc-2".into(),
        name: "fast".into(),
        input: json!({}),
    };
    // A short timeout that would trip if the tool hung; a fast tool must
    // still return its real result, not the timeout error.
    let out = execute_call_with_timeout(
        &tc,
        &session,
        &registry,
        &sink,
        Some(Duration::from_secs(30)),
    )
    .await;
    assert!(!out.is_error);
    assert_eq!(out.content, "done");
}

/// A tool that wraps synchronous blocking work in `spawn_blocking` and
/// sleeps ~200ms, simulating a real search/ls directory scan. Exercises
/// the turn_cancel interrupt path: with `spawn_blocking` the async worker
/// thread is free to poll the cancel token, so firing turn_cancel mid-scan
/// produces "turn interrupted" rather than blocking until completion.
struct BlockingTool;

#[async_trait]
impl Tool for BlockingTool {
    fn name(&self) -> &str {
        "block"
    }
    fn description(&self) -> &str {
        "blocks for 200ms in spawn_blocking"
    }
    fn parameters(&self) -> serde_json::Value {
        json!({})
    }
    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &ToolContext,
    ) -> anyhow::Result<ToolOutput> {
        let out = tokio::task::spawn_blocking(move || -> ToolOutput {
            std::thread::sleep(std::time::Duration::from_millis(200));
            ToolOutput::ok("blocking done")
        })
        .await
        .unwrap_or_else(|e| ToolOutput::err(format!("blocking task failed: {e}")));
        Ok(out)
    }
}

// turn_cancel must interrupt a spawn_blocking tool mid-execution. Before the
// search/ls fix, synchronous tools hijacked the worker thread and the
// cancel token was never polled. With spawn_blocking the blocking work runs
// on a dedicated thread, so the async select! can poll turn_cancel and win.
#[tokio::test]
async fn turn_cancel_interrupts_blocking_tool() {
    let session = make_session();
    let registry: HashMap<String, ToolArc> =
        [("block".to_string(), Arc::new(BlockingTool) as ToolArc)]
            .into_iter()
            .collect();
    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));
    let tc = CompletedToolCall {
        id: "tc-block".into(),
        name: "block".into(),
        input: json!({}),
    };

    // Grab the turn_cancel token before executing.
    let turn_cancel = session.turn_cancel.as_ref().unwrap().clone();

    // Fire turn_cancel concurrently after a short delay (well within the
    // 200ms blocking window).
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        if let Ok(g) = turn_cancel.lock() {
            g.cancel();
        }
    });

    let out = execute_call_with_timeout(
        &tc,
        &session,
        &registry,
        &sink,
        // Generous timeout so only turn_cancel can win.
        Some(Duration::from_secs(10)),
    )
    .await;

    assert!(out.is_error);
    assert!(
        out.content.contains("turn interrupted"),
        "expected 'turn interrupted', got: {}",
        out.content
    );
}

// The blocking tool must still complete normally when no cancel fires —
// spawn_blocking does not break the happy path.
#[tokio::test]
async fn blocking_tool_completes_when_not_interrupted() {
    let session = make_session();
    let registry: HashMap<String, ToolArc> =
        [("block".to_string(), Arc::new(BlockingTool) as ToolArc)]
            .into_iter()
            .collect();
    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));
    let tc = CompletedToolCall {
        id: "tc-block-ok".into(),
        name: "block".into(),
        input: json!({}),
    };

    let out = execute_call_with_timeout(
        &tc,
        &session,
        &registry,
        &sink,
        Some(Duration::from_secs(10)),
    )
    .await;

    assert!(!out.is_error);
    assert_eq!(out.content, "blocking done");
}
/// With `timeout: None` the safety net must never fire: a perpetually-pending
/// tool stays pending (responds only to a cancel), rather than erroring with a
/// "timed out" message. This is the bash exemption — bash has its own internal
/// timeout (BASH_TIMEOUT_SECS) and does not rely on this safety net.
#[tokio::test]
async fn none_timeout_never_fires_for_hung_tool() {
    let session = make_session();
    let registry: HashMap<String, ToolArc> =
        [("hang".to_string(), Arc::new(HangingTool) as ToolArc)]
            .into_iter()
            .collect();
    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));
    let tc = CompletedToolCall {
        id: "tc-3".into(),
        name: "hang".into(),
        input: json!({}),
    };
    let call = execute_call_with_timeout(&tc, &session, &registry, &sink, None);
    // The call should NOT resolve on its own (no deadline, hung tool). Race it
    // against a short outer deadline and confirm it was still pending.
    if let Ok(out) = tokio::time::timeout(Duration::from_millis(120), call).await {
        panic!("None deadline should never fire; got: {}", out.content);
    }
}

/// `supervise::force_cancel_subagent` (the grace-expiry fallback) must
/// replicate the critical side-effects of the subagent body's cleanup: mark
/// the DB task Cancelled, prune the stale registry entries, and emit
/// SubagentEnd.
#[tokio::test]
async fn force_cancel_marks_task_and_prunes_registries() {
    use super::super::supervise::force_cancel_subagent;
    use opencoder_store::{Store, SubagentStatus, SubagentTaskRecord, TursoStore};

    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&opencoder_store::SessionMeta {
            id: "force-cancel-parent".into(),
            title: None,
            agent: Some("act".into()),
            model: Some("m".into()),
            workdir_hash: None,
            created_at: 0,
            updated_at: 0,
            summary: None,
            summary_seq: None,
            summary_images: vec![],
            handoff_seq: None,
            handoff_plan: None,
            skill: None,
            task_type: None,
            requirement: None,
            kind: None,
        })
        .await
        .unwrap();
    store
        .create_session(&opencoder_store::SessionMeta {
            id: "child-1".into(),
            title: None,
            agent: Some("explore".into()),
            model: Some("m".into()),
            workdir_hash: None,
            created_at: 0,
            updated_at: 0,
            summary: None,
            summary_seq: None,
            summary_images: vec![],
            handoff_seq: None,
            handoff_plan: None,
            skill: None,
            task_type: None,
            requirement: None,
            kind: None,
        })
        .await
        .unwrap();
    store
        .create_subagent_task(&SubagentTaskRecord {
            task_id: "call-1".into(),
            name: None,
            parent_session_id: "force-cancel-parent".into(),
            child_session_id: "child-1".into(),
            parent_message_id: None,
            agent: "explore".into(),
            prompt: "x".into(),
            result: None,
            status: SubagentStatus::Running,
            ok: None,
            started_at: 0,
            completed_at: None,
        })
        .await
        .unwrap();

    // Build a session with the store and pre-populated registry entries.
    // The session is the task's parent: the cancel is keyed by the
    // (parent_session_id, task_id) identity pair.
    let mut session = make_session();
    session.id = "force-cancel-parent".into();
    session = session.with_store(store.clone());
    let call_id = "call-1";
    let token = CancellationToken::new();
    session
        .child_cancels
        .lock()
        .unwrap()
        .insert(call_id.to_string(), token);
    session
        .child_turn_cancels
        .lock()
        .unwrap()
        .insert(call_id.to_string(), {
            Arc::new(Mutex::new(CancellationToken::new()))
        });
    session
        .child_steer_gates
        .lock()
        .unwrap()
        .insert(call_id.to_string(), crate::SubagentSteerGate::new());

    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));

    force_cancel_subagent(
        session.store.clone(),
        session.child_cancels.clone(),
        session.child_turn_cancels.clone(),
        session.child_steer_gates.clone(),
        &sink,
        &session.id,
        call_id,
    )
    .await;

    // DB task must be Cancelled.
    let tasks = store
        .list_subagent_tasks("force-cancel-parent")
        .await
        .unwrap();
    store
        .create_session(&opencoder_store::SessionMeta {
            id: "child-1".into(),
            title: None,
            agent: Some("explore".into()),
            model: Some("m".into()),
            workdir_hash: None,
            created_at: 0,
            updated_at: 0,
            summary: None,
            summary_seq: None,
            summary_images: vec![],
            handoff_seq: None,
            handoff_plan: None,
            skill: None,
            task_type: None,
            requirement: None,
            kind: None,
        })
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    assert!(
        matches!(tasks[0].status, SubagentStatus::Cancelled),
        "task must be Cancelled after force_cancel, got {:?}",
        tasks[0].status
    );
    // Registries must be pruned.
    assert!(
        session.child_cancels.lock().unwrap().is_empty(),
        "child_cancels must be empty after force_cancel"
    );
    assert!(
        session.child_turn_cancels.lock().unwrap().is_empty(),
        "child_turn_cancels must be empty after force_cancel"
    );
    assert!(
        session.child_steer_gates.lock().unwrap().is_empty(),
        "child_steer_gates must be empty after force_cancel"
    );
}

#[tokio::test]
async fn sidecar_cannot_farm_mutations_out_via_task() {
    // rules/01 regression (brief #2): the generic gate never sees `task`
    // (it early-returns above), so a sidecar could spawn a full
    // write-capable subagent and mutate the repo through it. The spawn
    // must be denied with the standard sidecar denial, before any child
    // session is created.
    let session = SessionState::new(
        "sess-sidecar-task",
        resolve_agent("sidecar").unwrap(),
        Config::default(),
        Arc::new(MockChatClient::new()) as Arc<dyn ChatStream>,
        std::env::temp_dir().join("opencoder-execute-tests"),
    );
    let registry: HashMap<String, ToolArc> = HashMap::new();
    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));
    let tc = CompletedToolCall {
        id: "tc-sidecar".into(),
        name: "task".into(),
        input: json!({
            "description": "edit files",
            "prompt": "mutate the working tree",
            "agent": "build"
        }),
    };
    let out = execute_call_with_timeout(&tc, &session, &registry, &sink, None).await;
    assert!(
        out.is_error,
        "sidecar task spawn must be denied, got: {}",
        out.content
    );
    assert!(
        out.content.contains("Blocked in sidecar"),
        "expected the sidecar denial, got: {}",
        out.content
    );
}

// ---- `task` background resolution (inline unless explicitly detached) ----

/// Pure resolution table: only an explicit `background: true` detaches. The
/// default is the inline foreground -- unset, `false`, `null` and any
/// non-bool value (the model garbled the field) all run inline; nothing but
/// the flag itself (no batch size, no other key) plays into the routing.
#[test]
fn background_requested_is_false_unless_explicitly_true() {
    assert!(
        !background_requested(&json!({"prompt": "p"})),
        "an unset call stays inline (the default)"
    );
    assert!(
        background_requested(&json!({"prompt": "p", "background": true})),
        "explicit true detaches"
    );
    assert!(
        !background_requested(&json!({"prompt": "p", "background": false})),
        "explicit false stays inline"
    );
    assert!(
        !background_requested(&json!({"prompt": "p", "background": null})),
        "null counts as unset"
    );
    // A non-bool value counts as unset (the model garbled the field).
    for garbled in [
        json!("yes"),
        json!("true"),
        json!(1),
        json!([true]),
        json!({}),
    ] {
        let input = json!({"prompt": "p", "background": garbled});
        assert!(
            !background_requested(&input),
            "non-bool {garbled} counts as unset"
        );
    }
    assert!(
        !background_requested(&json!({"prompt": "p", "other": true})),
        "a flag under another key is ignored"
    );
    assert!(
        background_requested(&json!({"prompt": "q", "background": true, "subagent_type": "build"})),
        "the routing depends on the flag only, not on the rest of the input"
    );
}

/// Session + scripted child for the dispatch tests: the child's single LLM
/// round answers with `CHILD_TEXT` and finishes.
fn task_session() -> SessionState {
    SessionState::new(
        "sess-task-bg",
        resolve_agent("act").unwrap(),
        Config {
            model: "m/g".into(),
            ..Config::default()
        },
        Arc::new(
            MockChatClient::new().push_script(vec![opencoder_llm::LlmEvent::Completed {
                text: CHILD_TEXT.into(),
                tool_calls: vec![],
                usage: None,
            }]),
        ) as Arc<dyn ChatStream>,
        std::env::temp_dir().join("opencoder-execute-tests"),
    )
}

const CHILD_TEXT: &str = "child findings: all clear";

/// A `task` call whose `background` field is `background` verbatim (`None`
/// leaves the key out, as a model that never mentions the flag would).
fn task_call(background: Option<serde_json::Value>) -> CompletedToolCall {
    let mut input = json!({"prompt": "investigate", "subagent_type": "explore"});
    if let Some(flag) = background {
        input["background"] = flag;
    }
    CompletedToolCall {
        id: "tc-task".into(),
        name: "task".into(),
        input,
    }
}

/// Dispatch one `task` call through the executor and return
/// `(output, background_pending_after)`.
async fn dispatch_task(background: Option<serde_json::Value>) -> (ToolOutput, bool) {
    let session = task_session();
    let registry: HashMap<String, ToolArc> = HashMap::new();
    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));
    let out =
        execute_call_with_timeout(&task_call(background), &session, &registry, &sink, None).await;
    (out, session.background.has_pending())
}

#[tokio::test]
async fn unset_task_call_stays_inline() {
    let (out, pending) = dispatch_task(None).await;
    assert!(!out.is_error, "inline child failed: {}", out.content);
    assert_eq!(
        out.content, CHILD_TEXT,
        "the call returns the child result itself"
    );
    assert!(!pending, "nothing was detached");
}

#[tokio::test]
async fn explicit_background_false_stays_inline() {
    let (out, pending) = dispatch_task(Some(json!(false))).await;
    assert!(!out.is_error, "inline child failed: {}", out.content);
    assert_eq!(out.content, CHILD_TEXT);
    assert!(!pending);
}

/// A non-bool `background` (the model garbled the field) counts as unset:
/// inline, like every other non-`true` value.
#[tokio::test]
async fn non_bool_background_counts_as_unset_and_stays_inline() {
    let (out, pending) = dispatch_task(Some(json!("yes"))).await;
    assert!(!out.is_error, "inline child failed: {}", out.content);
    assert_eq!(out.content, CHILD_TEXT, "no detachment on a garbled flag");
    assert!(!pending);
}

/// A batch of `task` calls with the flag unset or explicitly `false` runs
/// INLINE and concurrently, exactly like the run loop's FuturesUnordered
/// batch: the batch size never detaches a call. Every call resolves with
/// its own child's result (no "started in the background" acknowledgement),
/// the batch as a whole is awaited until the last child reported, and
/// nothing is left pending on the hub.
#[tokio::test]
async fn batched_task_calls_run_inline_and_the_batch_is_awaited() {
    let child_round = || opencoder_llm::LlmEvent::Completed {
        text: CHILD_TEXT.into(),
        tool_calls: vec![],
        usage: None,
    };
    let mut mock = MockChatClient::new();
    for _ in 0..3 {
        mock = mock.push_script(vec![child_round()]);
    }
    let session = SessionState::new(
        "sess-task-batch",
        resolve_agent("act").unwrap(),
        Config {
            model: "m/g".into(),
            ..Config::default()
        },
        Arc::new(mock) as Arc<dyn ChatStream>,
        std::env::temp_dir().join("opencoder-execute-tests"),
    );
    let registry: HashMap<String, ToolArc> = HashMap::new();
    let mut noop: Box<dyn FnMut(SessionEvent) + Send> = Box::new(|_| {});
    let sink: Sink<'_> = Arc::new(Mutex::new(&mut *noop));
    let calls = [
        task_call(None),
        task_call(None),
        task_call(Some(json!(false))),
    ];
    let session_ref: &SessionState = &session;
    let registry_ref: &HashMap<String, ToolArc> = &registry;
    let outs =
        futures::future::join_all(
            calls.iter().map(|tc| {
                let sink = Arc::clone(&sink);
                async move {
                    execute_call_with_timeout(tc, session_ref, registry_ref, &sink, None).await
                }
            }),
        )
        .await;
    assert_eq!(outs.len(), 3, "the batch is awaited to the last child");
    for out in &outs {
        assert!(!out.is_error, "inline child failed: {}", out.content);
        assert_eq!(
            out.content, CHILD_TEXT,
            "each call carries its child's result, no detached acknowledgement"
        );
    }
    assert!(
        !session.background.has_pending(),
        "an inline batch leaves nothing pending on the hub"
    );
}

#[tokio::test]
async fn explicit_background_true_detaches_the_call() {
    let (out, pending) = dispatch_task(Some(json!(true))).await;
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.contains("started in the background"),
        "{}",
        out.content
    );
    assert!(pending, "the detached child counts as pending");
}

#[tokio::test]
#[cfg(unix)]
async fn plan_mode_blocks_mutating_background_bash_before_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = SessionState::new(
        "sess-plan-bg-guard",
        opencoder_core::resolve_agent("plan").unwrap(),
        opencoder_core::Config::default(),
        Arc::new(opencoder_llm::MockChatClient::new()) as Arc<dyn opencoder_llm::ChatStream>,
        dir.path().to_path_buf(),
    );
    crate::tools::bash::bg_launch::clear_for_session(&session.id);
    let registry = crate::tools::registry();
    let mut noop: Box<dyn FnMut(crate::SessionEvent) + Send> = Box::new(|_| {});
    let sink: super::super::event::Sink<'_> = Arc::new(std::sync::Mutex::new(&mut *noop));
    let tc = CompletedToolCall {
        id: "tc-plan-bg".into(),
        name: "bash".into(),
        input: serde_json::json!({
            "command": "touch should_not_exist",
            "background": true
        }),
    };
    let out = super::execute_call(&tc, &session, &registry, &sink).await;
    assert!(
        out.is_error,
        "plan mode must block mutating background bash: {}",
        out.content
    );
    assert!(
        crate::tools::bash::bg_launch::list_for_session(&session.id).is_empty(),
        "blocked command must not spawn a background shell"
    );
    assert!(!dir.path().join("should_not_exist").exists());
    // Suppress unused mut warning if session is immutable.
    let _ = &mut session;
}

#[tokio::test]
#[cfg(unix)]
async fn act_mode_runner_dispatches_background_bash_and_returns_ack() {
    let _g = crate::tools::bg::test_registry_mutex().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let session = SessionState::new(
        "sess-act-bg-dispatch",
        opencoder_core::resolve_agent("act").unwrap(),
        opencoder_core::Config::default(),
        Arc::new(opencoder_llm::MockChatClient::new()) as Arc<dyn opencoder_llm::ChatStream>,
        dir.path().to_path_buf(),
    );
    crate::tools::bash::bg_launch::clear_for_session(&session.id);
    let registry = crate::tools::registry();
    let mut noop: Box<dyn FnMut(crate::SessionEvent) + Send> = Box::new(|_| {});
    let sink: super::super::event::Sink<'_> = Arc::new(std::sync::Mutex::new(&mut *noop));
    let tc = CompletedToolCall {
        id: "tc-act-bg".into(),
        name: "bash".into(),
        input: serde_json::json!({
            "command": "echo runner-bg-ok",
            "background": true
        }),
    };
    let out = super::execute_call(&tc, &session, &registry, &sink).await;
    assert!(!out.is_error, "expected ack, got: {}", out.content);
    assert!(out.content.starts_with("bg bg-"), "ack: {}", out.content);
    let snaps = crate::tools::bash::bg_launch::list_for_session(&session.id);
    assert_eq!(snaps.len(), 1);
    crate::tools::bash::bg_launch::clear_for_session(&session.id);
}

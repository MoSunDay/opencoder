//! End-to-end completion gate tests for session-scoped background shells (`/bg`):
//!
//! 1. Starting `bash(background: true)` followed by plain text never emits `Done`
//!    early: the runner parks ("waiting for 1 background shell(s)"), injects the
//!    shell output once it exits, runs a follow-up model turn, persists `bg_shells`,
//!    and emits a single `Done` only after the turn finishes.
//! 2. Queued inputs and `/plan` mode switches admitted while a `/bg` shell is still
//!    running stay pending until the shell exits and its injected result is answered.
//! 3. Exiting `run_loop` early on an LLM error drops `BackgroundGuard` and
//!    terminates every still-running background shell cleanly.

#![cfg(unix)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::{resolve_agent, Config, Role};
use opencoder_llm::{ChatRequest, ChatStream, CompletedToolCall, LlmEvent, Usage};
use opencoder_session::tools::bash::bg_launch::{clear_for_session, BgShellStatus as LiveStatus};
use opencoder_session::{
    get_live_bg_shell, list_live_bg_shells, run_with_registry, SessionEvent, SessionState,
};
use opencoder_store::{BgShellStatus, Delivery, SessionInput, Store, TursoStore};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

enum ScriptStep {
    Ok(Vec<LlmEvent>),
    Err(&'static str),
}

struct ScriptedClient {
    steps: Mutex<VecDeque<ScriptStep>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl ScriptedClient {
    fn new(steps: Vec<ScriptStep>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl ChatStream for ScriptedClient {
    fn chat_stream(&self, req: ChatRequest) -> anyhow::Result<mpsc::Receiver<LlmEvent>> {
        self.requests.lock().unwrap().push(req);
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| ScriptStep::Ok(text_turn("fallback")));
        match step {
            ScriptStep::Err(msg) => Err(anyhow::anyhow!("{msg}")),
            ScriptStep::Ok(events) => {
                let (tx, rx) = mpsc::channel(16);
                tokio::spawn(async move {
                    for ev in events {
                        let _ = tx.send(ev).await;
                    }
                });
                Ok(rx)
            }
        }
    }
}

fn config() -> Config {
    Config {
        model: "mock/test".into(),
        ..Default::default()
    }
}

fn bg_bash_turn(id: &str, command: &str) -> Vec<LlmEvent> {
    vec![LlmEvent::Completed {
        text: String::new(),
        tool_calls: vec![CompletedToolCall {
            id: id.into(),
            name: "bash".into(),
            input: json!({ "command": command, "background": true }),
        }],
        usage: Some(Usage {
            input_tokens: 10,
            output_tokens: 5,
            total_tokens: 15,
            ..Default::default()
        }),
    }]
}

fn text_turn(text: &str) -> Vec<LlmEvent> {
    vec![
        LlmEvent::TextDelta(text.into()),
        LlmEvent::Completed {
            text: text.into(),
            tool_calls: vec![],
            usage: Some(Usage {
                input_tokens: 10,
                output_tokens: 5,
                total_tokens: 15,
                ..Default::default()
            }),
        },
    ]
}

#[tokio::test]
async fn bg_shell_blocks_done_until_exit_and_delivers_result() {
    let sid = "sess-bg-gate-basic";
    clear_for_session(sid);
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());

    let client = Arc::new(ScriptedClient::new(vec![
        ScriptStep::Ok(bg_bash_turn("tc-bg-1", "sleep 0.35; echo bg-gate-ok")),
        ScriptStep::Ok(text_turn("Started background command.")),
        ScriptStep::Ok(text_turn("All finished after background output.")),
    ]));

    let mut session = SessionState::new(
        sid,
        resolve_agent("act").unwrap(),
        config(),
        client.clone() as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store.clone())
    .with_cancel(CancellationToken::new());

    let registry = opencoder_session::tools::registry();
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_cb = events.clone();

    tokio::time::timeout(
        Duration::from_secs(15),
        run_with_registry(
            &mut session,
            "run bg".into(),
            vec![],
            &registry,
            move |ev| {
                events_cb.lock().unwrap().push(ev);
            },
        ),
    )
    .await
    .expect("run finished within 15s")
    .expect("run succeeded");

    let events = events.lock().unwrap().clone();
    let start_idx = events
        .iter()
        .position(|e| matches!(e, SessionEvent::BgShellStart { .. }))
        .expect("BgShellStart emitted");
    let wait_idx = events
        .iter()
        .position(
            |e| matches!(e, SessionEvent::Status(s) if s == "waiting for 1 background shell(s)"),
        )
        .expect("waiting status emitted");
    let end_idx = events
        .iter()
        .position(|e| {
            matches!(
                e,
                SessionEvent::BgShellEnd {
                    ok: true,
                    cancelled: false,
                    exit_code: Some(0),
                    ..
                }
            )
        })
        .expect("BgShellEnd(ok=true, exit=0) emitted");
    let done_indices: Vec<usize> = events
        .iter()
        .enumerate()
        .filter_map(|(i, e)| matches!(e, SessionEvent::Done).then_some(i))
        .collect();

    assert_eq!(done_indices.len(), 1, "exactly one Done frame: {events:?}");
    assert!(start_idx < wait_idx, "start before wait");
    assert!(wait_idx < end_idx, "wait before BgShellEnd");
    assert!(
        done_indices[0] > end_idx,
        "Done must NEVER fire before BgShellEnd: end={end_idx}, done={done_indices:?}"
    );

    let recorded = client.requests();
    assert_eq!(
        recorded.len(),
        3,
        "launch -> plain reply -> answer bg result"
    );
    assert!(
        recorded[2]
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.synthetic && m.text().contains("bg-gate-ok")),
        "injected bg output missing from round 3 request"
    );

    let rows = store.list_bg_shells(sid).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, BgShellStatus::Completed);
    assert_eq!(rows[0].exit_code, Some(0));

    clear_for_session(sid);
}

#[tokio::test]
async fn queued_prompt_and_plan_switch_stay_pending_until_bg_shell_finishes() {
    let sid = "sess-bg-gate-queue";
    clear_for_session(sid);
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());

    let client = Arc::new(ScriptedClient::new(vec![
        ScriptStep::Ok(bg_bash_turn("tc-bg-q", "sleep 0.6; echo bg-queue-ok")),
        ScriptStep::Ok(text_turn("Launched bg job.")),
        ScriptStep::Ok(text_turn("Answered bg job in act mode.")),
        ScriptStep::Ok(text_turn("Answered queued prompt in plan mode.")),
    ]));

    let mut session = SessionState::new(
        sid,
        resolve_agent("act").unwrap(),
        config(),
        client.clone() as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store.clone())
    .with_cancel(CancellationToken::new());

    let registry = opencoder_session::tools::registry();
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_cb = events.clone();

    let enqueuer = tokio::spawn({
        let events = events.clone();
        let store = store.clone();
        async move {
            loop {
                if events
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|e| matches!(e, SessionEvent::Status(s) if s == "waiting for 1 background shell(s)"))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            for (id, prompt) in [("q-plan", "/plan"), ("q-next", "after-bg-followup")] {
                store
                    .admit_input(&SessionInput {
                        seq: None,
                        id: id.into(),
                        session_id: sid.into(),
                        delivery: Delivery::Queue,
                        prompt: prompt.into(),
                        images: vec![],
                        admitted_seq: 0,
                        promoted_seq: None,
                        display_text: None,
                    })
                    .await
                    .unwrap();
            }
        }
    });

    tokio::time::timeout(
        Duration::from_secs(15),
        run_with_registry(&mut session, "start".into(), vec![], &registry, move |ev| {
            events_cb.lock().unwrap().push(ev);
        }),
    )
    .await
    .expect("run finished within 15s")
    .expect("run succeeded");
    enqueuer.await.unwrap();

    let events = events.lock().unwrap().clone();
    let end_idx = events
        .iter()
        .position(|e| matches!(e, SessionEvent::BgShellEnd { ok: true, .. }))
        .expect("BgShellEnd emitted");
    let switch_idx = events
        .iter()
        .position(|e| matches!(e, SessionEvent::AgentSwitch(a) if a == "plan"))
        .expect("queued /plan applied after bg shell");
    let queue_idx = events
        .iter()
        .position(|e| matches!(e, SessionEvent::QueueConsumed { text, .. } if text == "after-bg-followup"))
        .expect("queued follow-up consumed after bg shell");
    let done_indices: Vec<usize> = events
        .iter()
        .enumerate()
        .filter_map(|(i, e)| matches!(e, SessionEvent::Done).then_some(i))
        .collect();

    assert!(switch_idx > end_idx, "/plan must NOT run before BgShellEnd");
    assert!(queue_idx > switch_idx, "queued follow-up runs after /plan");
    assert_eq!(done_indices.len(), 1, "single Done at very end");
    assert!(done_indices[0] > queue_idx);
    assert_eq!(session.agent.name, "plan");

    let recorded = client.requests();
    assert_eq!(recorded.len(), 4);
    assert!(recorded[2]
        .messages
        .iter()
        .any(|m| m.synthetic && m.text().contains("bg-queue-ok")));
    assert!(!recorded[2]
        .messages
        .iter()
        .any(|m| m.text().contains("after-bg-followup")));
    assert!(recorded[3]
        .messages
        .iter()
        .any(|m| m.text().contains("after-bg-followup")));

    clear_for_session(sid);
}

#[tokio::test]
async fn background_guard_cancels_live_bg_shell_when_run_errors() {
    let sid = "sess-bg-guard-drop";
    clear_for_session(sid);
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(ScriptedClient::new(vec![
        ScriptStep::Ok(bg_bash_turn("tc-bg-err", "sleep 30")),
        ScriptStep::Err("simulated provider failure"),
    ]));

    let mut session = SessionState::new(
        sid,
        resolve_agent("act").unwrap(),
        config(),
        client as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_cancel(CancellationToken::new());

    let registry = opencoder_session::tools::registry();
    let res = run_with_registry(&mut session, "launch".into(), vec![], &registry, |_| {}).await;
    assert!(res.is_err(), "expected simulated LLM error");

    let snaps = list_live_bg_shells(sid);
    assert_eq!(snaps.len(), 1, "one bg shell was spawned");
    let bg_id = snaps[0].bg_id.clone();

    tokio::time::timeout(Duration::from_secs(5), async {
        while !get_live_bg_shell(sid, &bg_id).is_some_and(|s| s.status == LiveStatus::Cancelled) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("BackgroundGuard Drop must terminate live bg shell");

    clear_for_session(sid);
}

//! Cancel cleanup and `build` subagent nested `/bg` watchdog keepalive tests.

#![cfg(unix)]

#[path = "bg_shell_cancel_and_build/build_nested.rs"]
mod build_nested;

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::{resolve_agent, Config, Tool};
use opencoder_llm::{ChatRequest, ChatStream, CompletedToolCall, LlmEvent, Usage};
use opencoder_session::tools::bash::bg_launch::{clear_for_session, BgShellStatus as LiveStatus};
use opencoder_session::tools::bash::BashTool;
use opencoder_session::{
    cancel_bg_shell, get_live_bg_shell, list_live_bg_shells, run_with_registry, SessionEvent,
    SessionState,
};
use opencoder_store::{BgShellStatus, Store, TursoStore};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type Handler = Box<dyn FnMut(&ChatRequest) -> Vec<LlmEvent> + Send>;

pub(crate) struct FnClient(Mutex<Handler>);

impl FnClient {
    pub(crate) fn new(f: impl FnMut(&ChatRequest) -> Vec<LlmEvent> + Send + 'static) -> Self {
        Self(Mutex::new(Box::new(f)))
    }
}

impl ChatStream for FnClient {
    fn chat_stream(&self, req: ChatRequest) -> anyhow::Result<mpsc::Receiver<LlmEvent>> {
        let events = (self.0.lock().unwrap())(&req);
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(async move {
            for ev in events {
                let _ = tx.send(ev).await;
            }
        });
        Ok(rx)
    }
}

fn usage() -> Option<Usage> {
    Some(Usage {
        input_tokens: 10,
        output_tokens: 5,
        total_tokens: 15,
        ..Default::default()
    })
}

pub(crate) fn text_turn(text: &str) -> Vec<LlmEvent> {
    vec![
        LlmEvent::TextDelta(text.into()),
        LlmEvent::Completed {
            text: text.into(),
            tool_calls: vec![],
            usage: usage(),
        },
    ]
}

pub(crate) fn tool_turn(calls: Vec<CompletedToolCall>) -> Vec<LlmEvent> {
    vec![LlmEvent::Completed {
        text: String::new(),
        tool_calls: calls,
        usage: usage(),
    }]
}

pub(crate) fn bg_call(id: &str, cmd: String) -> CompletedToolCall {
    CompletedToolCall {
        id: id.into(),
        name: "bash".into(),
        input: json!({"command": cmd, "background": true}),
    }
}

pub(crate) fn pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success())
}

pub(crate) async fn wait_for_pid_file(path: &Path) -> u32 {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(raw) = std::fs::read_to_string(path) {
                if let Ok(pid) = raw.trim().parse::<u32>() {
                    return pid;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("grandchild pid file written")
}

async fn wait_for_status(events: &Arc<Mutex<Vec<SessionEvent>>>, target: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, SessionEvent::Status(s) if s == target))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected status emitted");
}

#[tokio::test]
async fn parent_hard_cancel_kills_bg_shell_and_grandchild_and_isolates_other_sessions() {
    let (sid, other_sid) = ("sess-bg-hard-cancel", "sess-bg-other-untouched");
    clear_for_session(sid);
    clear_for_session(other_sid);
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("gpid.txt");

    let other_ctx = opencoder_core::ToolContext {
        extra_env: vec![],
        session_id: other_sid.into(),
        message_id: "m-other".into(),
        agent: "act".into(),
        working_dir: dir.path().to_path_buf(),
        max_output: 100_000,
        proxy: None,
        tools_path: None,
    };
    let other_out = BashTool::default()
        .execute(
            json!({"command": "sleep 30", "background": true}),
            &other_ctx,
        )
        .await
        .unwrap();
    assert!(!other_out.is_error, "{}", other_out.content);
    let other_bg_id = list_live_bg_shells(other_sid)[0].bg_id.clone();

    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mut turn = 0usize;
    let cmd = format!("sleep 60 & echo $! > {}; wait", pid_file.display());
    let client = Arc::new(FnClient::new(move |_| {
        turn += 1;
        if turn == 1 {
            tool_turn(vec![bg_call("tc-hc", cmd.clone())])
        } else {
            text_turn("waiting")
        }
    }));

    let cancel = CancellationToken::new();
    let mut session = SessionState::new(
        sid,
        resolve_agent("act").unwrap(),
        Config {
            model: "mock/test".into(),
            ..Default::default()
        },
        client as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store.clone())
    .with_cancel(cancel.clone());

    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = events.clone();
    let killer = tokio::spawn({
        let events = events.clone();
        let cancel = cancel.clone();
        let pf = pid_file.clone();
        async move {
            let gpid = wait_for_pid_file(&pf).await;
            wait_for_status(&events, "waiting for 1 background shell(s)").await;
            assert!(pid_alive(gpid), "grandchild alive before cancel");
            cancel.cancel();
            gpid
        }
    });

    let registry = opencoder_session::tools::registry();
    tokio::time::timeout(
        Duration::from_secs(10),
        run_with_registry(&mut session, "go".into(), vec![], &registry, move |ev| {
            cb.lock().unwrap().push(ev);
        }),
    )
    .await
    .expect("run exited promptly")
    .expect("cancel returns Ok");
    let gpid = killer.await.unwrap();

    tokio::time::timeout(Duration::from_secs(1), async {
        while pid_alive(gpid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("grandchild killed within 1s");

    let rows = store.list_bg_shells(sid).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, BgShellStatus::Cancelled);

    let evs = events.lock().unwrap().clone();
    let end_idx = evs
        .iter()
        .position(|e| {
            matches!(
                e,
                SessionEvent::BgShellEnd {
                    cancelled: true,
                    ..
                }
            )
        })
        .expect("BgShellEnd(cancelled=true) emitted");
    let done_idx = evs
        .iter()
        .position(|e| matches!(e, SessionEvent::Done))
        .expect("Done emitted");
    assert!(end_idx < done_idx);

    assert_eq!(
        get_live_bg_shell(other_sid, &other_bg_id).unwrap().status,
        LiveStatus::Running
    );
    let _ = cancel_bg_shell(other_sid, &other_bg_id, None).await;
    clear_for_session(sid);
    clear_for_session(other_sid);
}

#[tokio::test]
async fn single_bg_shell_cancel_kills_only_target_while_sibling_completes() {
    let sid = "sess-bg-single-cancel";
    clear_for_session(sid);
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());

    let mut turn = 0usize;
    let client = Arc::new(FnClient::new(move |_| {
        turn += 1;
        match turn {
            1 => tool_turn(vec![
                bg_call("tc-kill", "sleep 30".into()),
                bg_call("tc-keep", "sleep 0.5; echo SIBLING_SURVIVED".into()),
            ]),
            2 => text_turn("Started two."),
            3 => text_turn("First done."),
            _ => text_turn("Second done."),
        }
    }));

    let mut session = SessionState::new(
        sid,
        resolve_agent("act").unwrap(),
        Config {
            model: "mock/test".into(),
            ..Default::default()
        },
        client as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store.clone())
    .with_cancel(CancellationToken::new());

    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = events.clone();
    let stopper = tokio::spawn({
        let events = events.clone();
        let store = store.clone();
        async move {
            wait_for_status(&events, "waiting for 2 background shell(s)").await;
            let target = list_live_bg_shells(sid)
                .into_iter()
                .find(|s| s.command == "sleep 30")
                .expect("sleep 30 shell running");
            cancel_bg_shell(sid, &target.bg_id, Some(&store)).await;
            target.bg_id
        }
    });

    let registry = opencoder_session::tools::registry();
    tokio::time::timeout(
        Duration::from_secs(15),
        run_with_registry(
            &mut session,
            "run two".into(),
            vec![],
            &registry,
            move |ev| {
                cb.lock().unwrap().push(ev);
            },
        ),
    )
    .await
    .expect("run finished")
    .expect("run succeeded");
    let cancelled_id = stopper.await.unwrap();

    let rows = store.list_bg_shells(sid).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter()
            .find(|r| r.bg_id == cancelled_id)
            .unwrap()
            .status,
        BgShellStatus::Cancelled
    );
    let sibling = rows.iter().find(|r| r.bg_id != cancelled_id).unwrap();
    assert_eq!(sibling.status, BgShellStatus::Completed);
    assert_eq!(sibling.exit_code, Some(0));
    assert!(session
        .messages
        .iter()
        .any(|m| m.text().contains("SIBLING_SURVIVED")));
    clear_for_session(sid);
}

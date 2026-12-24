//! Serial delivery, `bg(action="read", ...)` continuation pointers, and
//! context compaction alignment tests for session-scoped background shells.

#![cfg(unix)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use opencoder_core::config::CompactionConfig;
use opencoder_core::{resolve_agent, Config, Message, Role};
use opencoder_llm::{ChatRequest, ChatStream, CompletedToolCall, LlmEvent, Usage};
use opencoder_session::tools::bash::bg_launch::clear_for_session;
use opencoder_session::{run_with_registry, SessionEvent, SessionState};
use opencoder_store::{Store, TursoStore};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type Handler = Box<dyn FnMut(usize, &ChatRequest) -> Vec<LlmEvent> + Send>;

struct DynamicClient {
    parent_turn: Mutex<usize>,
    parent_requests: Mutex<Vec<ChatRequest>>,
    compaction_calls: Mutex<usize>,
    handler: Mutex<Handler>,
}

impl DynamicClient {
    fn new(handler: impl FnMut(usize, &ChatRequest) -> Vec<LlmEvent> + Send + 'static) -> Self {
        Self {
            parent_turn: Mutex::new(0),
            parent_requests: Mutex::new(Vec::new()),
            compaction_calls: Mutex::new(0),
            handler: Mutex::new(Box::new(handler)),
        }
    }

    fn parent_requests(&self) -> Vec<ChatRequest> {
        self.parent_requests.lock().unwrap().clone()
    }

    fn compaction_calls(&self) -> usize {
        *self.compaction_calls.lock().unwrap()
    }
}

impl ChatStream for DynamicClient {
    fn chat_stream(&self, req: ChatRequest) -> anyhow::Result<mpsc::Receiver<LlmEvent>> {
        let is_compaction = req
            .messages
            .first()
            .is_some_and(|m| m.id == "compaction-system");
        let events = if is_compaction {
            let mut n = self.compaction_calls.lock().unwrap();
            *n += 1;
            text_turn(&format!("COMPACTION_SUMMARY_{}", *n), 120)
        } else {
            let mut turn = self.parent_turn.lock().unwrap();
            let idx = *turn;
            *turn += 1;
            self.parent_requests.lock().unwrap().push(req.clone());
            (self.handler.lock().unwrap())(idx, &req)
        };
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(async move {
            for ev in events {
                let _ = tx.send(ev).await;
            }
        });
        Ok(rx)
    }
}

fn usage(input_tokens: u64) -> Option<Usage> {
    Some(Usage {
        input_tokens,
        output_tokens: 10,
        total_tokens: input_tokens + 10,
        ..Default::default()
    })
}

fn text_turn(text: &str, input_tokens: u64) -> Vec<LlmEvent> {
    vec![
        LlmEvent::TextDelta(text.into()),
        LlmEvent::Completed {
            text: text.into(),
            tool_calls: vec![],
            usage: usage(input_tokens),
        },
    ]
}

fn tool_turn(calls: Vec<CompletedToolCall>, input_tokens: u64) -> Vec<LlmEvent> {
    vec![LlmEvent::Completed {
        text: String::new(),
        tool_calls: calls,
        usage: usage(input_tokens),
    }]
}

fn bg_call(id: &str, cmd: String) -> CompletedToolCall {
    CompletedToolCall {
        id: id.into(),
        name: "bash".into(),
        input: json!({ "command": cmd, "background": true }),
    }
}

fn is_shell_notification(m: &Message) -> bool {
    m.role == Role::User
        && m.synthetic
        && m.display
            .as_deref()
            .is_some_and(|d| d.starts_with("background shell "))
}

fn parse_bg_read_pointer(text: &str) -> Option<(String, usize)> {
    let rest = text.split_once("bg(action=\"read\", id=\"")?.1;
    let (id, rest) = rest.split_once("\", offset=")?;
    let offset_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    Some((id.to_string(), offset_str.parse().ok()?))
}

async fn run_case(
    sid: &str,
    threshold: u64,
    tail_turns: u32,
    max_chars: usize,
    client: Arc<DynamicClient>,
) -> Vec<SessionEvent> {
    clear_for_session(sid);
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let cfg = Config {
        model: "mock/test".into(),
        subagent_result_max_chars: Some(max_chars),
        compaction: CompactionConfig {
            auto: true,
            context_threshold: threshold,
            tail_turns,
            reserved: 0,
            buffer: None,
        },
        ..Default::default()
    };
    let mut session = SessionState::new(
        sid,
        resolve_agent("act").unwrap(),
        cfg,
        client as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store)
    .with_cancel(CancellationToken::new());

    let registry = opencoder_session::tools::registry();
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = events.clone();
    tokio::time::timeout(
        Duration::from_secs(20),
        run_with_registry(&mut session, "run".into(), vec![], &registry, move |ev| {
            cb.lock().unwrap().push(ev);
        }),
    )
    .await
    .expect("finished within 20s")
    .expect("run succeeded");
    clear_for_session(sid);
    let out = events.lock().unwrap().clone();
    out
}

#[tokio::test]
async fn two_bg_shells_finishing_together_deliver_serially_one_per_round() {
    let client = Arc::new(DynamicClient::new(|turn, _| match turn {
        0 => tool_turn(
            vec![
                bg_call("tc-a", "sleep 0.25; echo SERIAL_ALPHA".into()),
                bg_call("tc-b", "sleep 0.25; echo SERIAL_BETA".into()),
            ],
            100,
        ),
        1 => text_turn("Started both.", 100),
        2 => text_turn("Handled first.", 100),
        _ => text_turn("Handled second.", 100),
    }));

    let events = run_case("sess-bg-serial-pair", 100_000, 0, 32_000, client.clone()).await;
    let reqs = client.parent_requests();
    assert_eq!(reqs.len(), 4, "dispatch, continue, shell #1, shell #2");
    let counts: Vec<usize> = reqs
        .iter()
        .map(|r| {
            r.messages
                .iter()
                .filter(|m| is_shell_notification(m))
                .count()
        })
        .collect();
    assert_eq!(counts, vec![0, 0, 1, 2], "1 new notification per round");

    let r2_text: String = reqs[2].messages.iter().map(Message::text).collect();
    assert_ne!(
        r2_text.contains("SERIAL_ALPHA"),
        r2_text.contains("SERIAL_BETA"),
        "round 3 carries strictly one shell result"
    );
    let r3_text: String = reqs[3].messages.iter().map(Message::text).collect();
    assert!(r3_text.contains("SERIAL_ALPHA") && r3_text.contains("SERIAL_BETA"));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, SessionEvent::Done))
            .count(),
        1
    );
}

#[tokio::test]
async fn large_bg_shell_burst_triggers_per_injection_compaction_and_bg_read_continuation() {
    let gen_cmd = |tag: &str| {
        format!(
            "sleep 0.2; for i in $(seq 1 400); do printf '{tag}-line-%03d-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\\n' \"$i\"; done"
        )
    };
    let read_target: Arc<Mutex<Option<(String, usize)>>> = Arc::new(Mutex::new(None));
    let read_target_cb = read_target.clone();

    let client = Arc::new(DynamicClient::new(move |turn, req| match turn {
        0 => tool_turn(
            vec![
                bg_call("tc-big-1", gen_cmd("BIGA")),
                bg_call("tc-big-2", gen_cmd("BIGB")),
            ],
            100,
        ),
        1 => text_turn("Both large shells started.", 100),
        2 => {
            let notif = req
                .messages
                .iter()
                .rev()
                .find(|m| is_shell_notification(m))
                .expect("injected shell #1 notification");
            let (id, offset) = parse_bg_read_pointer(&notif.text())
                .expect("truncated bg shell carries bg(action=\"read\", ...) pointer");
            *read_target_cb.lock().unwrap() = Some((id.clone(), offset));
            tool_turn(
                vec![CompletedToolCall {
                    id: "tc-read-cont".into(),
                    name: "bg".into(),
                    input: json!({"action": "read", "id": id, "offset": offset, "limit": 5}),
                }],
                100,
            )
        }
        3 => text_turn("Paged continuation of first shell.", 100),
        _ => {
            let notif = req
                .messages
                .iter()
                .rev()
                .find(|m| is_shell_notification(m))
                .expect("injected shell #2 notification");
            assert!(
                parse_bg_read_pointer(&notif.text()).is_some(),
                "second shell must also carry bg read pointer"
            );
            text_turn("Handled second large shell.", 100)
        }
    }));

    let events = run_case("sess-bg-compact-burst", 6_500, 1, 20_000, client.clone()).await;
    let compactions = events
        .iter()
        .filter(|e| matches!(e, SessionEvent::Compaction(_)))
        .count();
    assert!(
        compactions >= 2 && client.compaction_calls() >= 2,
        "each large bg injection triggers compaction: compactions={compactions}"
    );

    let (_id, offset) = read_target.lock().unwrap().clone().expect("parsed pointer");
    let bg_read_out = events
        .iter()
        .find_map(|e| match e {
            SessionEvent::ToolEnd {
                name,
                output,
                is_error,
                ..
            } if name == "bg" => Some((output.clone(), *is_error)),
            _ => None,
        })
        .expect("bg read tool ran");
    assert!(!bg_read_out.1, "bg read succeeded: {}", bg_read_out.0);
    assert!(
        bg_read_out.0.contains(&format!("{offset}: "))
            && bg_read_out.0.contains(&format!("-line-{offset:03}-")),
        "bg(read) must land on exact 1-based offset {offset}: {}",
        bg_read_out.0
    );
}

#[tokio::test]
async fn compaction_during_live_bg_shell_preserves_tracking_and_delivers_after_summary() {
    let client = Arc::new(DynamicClient::new(|turn, _| match turn {
        0 => tool_turn(
            vec![bg_call(
                "tc-bg-live",
                "sleep 0.6; echo AFTER_COMPACT_BG_OK".into(),
            )],
            100,
        ),
        1 => tool_turn(
            vec![CompletedToolCall {
                id: "tc-fg".into(),
                name: "bash".into(),
                input: json!({"command": "echo trigger-compact"}),
            }],
            9_000,
        ),
        2 => text_turn("Continuing after compaction.", 200),
        _ => text_turn("Saw bg output after summary.", 200),
    }));

    let events = run_case("sess-bg-live-compact", 6_500, 0, 32_000, client.clone()).await;
    let compact_idx = events
        .iter()
        .position(|e| matches!(e, SessionEvent::Compaction(_)))
        .expect("compaction ran while bg shell was live");
    let end_idx = events
        .iter()
        .position(|e| matches!(e, SessionEvent::BgShellEnd { ok: true, .. }))
        .expect("live bg shell completed after compaction");
    let done_idx = events
        .iter()
        .position(|e| matches!(e, SessionEvent::Done))
        .expect("Done emitted after post-compaction delivery");
    assert!(compact_idx < end_idx && end_idx < done_idx);

    let last_req = client.parent_requests().pop().expect("final request");
    let joined: String = last_req.messages.iter().map(Message::text).collect();
    assert!(joined.contains("COMPACTION_SUMMARY_1") && joined.contains("AFTER_COMPACT_BG_OK"));
}

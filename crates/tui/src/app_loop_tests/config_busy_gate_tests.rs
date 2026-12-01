//! Busy-turn refusal for the worker-acknowledged config outcome (`/env`) and
//! the ack-free mid-turn paths of the session-only `/model` pick and every
//! persisted Save.
//!
//! The local worker runs a whole LLM turn inside one `process_cmd` and only
//! drains (and acks) config commands between turns. Awaiting that ack from
//! the single UI event loop froze the TUI until the turn ended — and
//! deadlocked outright once the event forwarder's bounded queue filled. The
//! dispatcher gate (`gate_config_menu`) keeps `/env` closed while a turn runs
//! (see `slash_action_tests`); `handle_model_outcome(.., running)` and
//! `drain_pending_env(.., running)` are the safety net for a turn that
//! started while a menu was already open. Everything but `ReloadEnv` has an
//! ack-free path: `/model`'s session-only selection is pushed onto the
//! session's `ModelSwitchQueue` with an immediate display commit (see
//! `model_midturn_switch_tests`); every Save (`/config` generation form,
//! `/model` list / provider form) writes disk, hands the reloaded config to
//! the same request-boundary queue and commits the outer state at once (see
//! `config_midturn_save_tests`).

use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc::error::TryRecvError;

use super::HOME_TEST_LOCK;
use crate::app::app_loop::*;
use crate::chat::{ChatBlock, ChatView};
use crate::command::EnvCommand;
use crate::model_menu::{EnvMenu, ModelMenu, ModelOutcome, ProviderList};
use crate::worker::{ConfigReloadScope, UiCmd};
use opencoder_core::{Config, ConfigMode, ProviderConfig};
use opencoder_llm::{ChatStream, MockChatClient};

pub(super) fn markers(chat: &ChatView) -> Vec<String> {
    chat.blocks
        .iter()
        .filter_map(|block| match block {
            ChatBlock::Marker(lines) => Some(
                lines
                    .iter()
                    .flat_map(|line| line.spans.iter())
                    .map(|span| span.content.as_ref())
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

/// The transient "the next request uses it" notices (`pending_notice_lines`):
/// rendered below the transcript while the pick / save awaits the runner's
/// verdict, never transcript markers.
pub(super) fn notice_texts(chat: &ChatView) -> Vec<String> {
    crate::model_session_switch::pending_notice_lines(chat)
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

fn enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())
}

/// Only the worker-acknowledged `/env` reload carries a refusal label; the
/// Saves (request-boundary queue), the session-only pick (session queue) and
/// the local outcomes (idle / cancel / quit) all stay usable mid-turn.
#[test]
fn worker_outcome_label_marks_only_worker_acked_outcomes() {
    assert_eq!(worker_outcome_label(&ModelOutcome::Idle), None);
    assert_eq!(worker_outcome_label(&ModelOutcome::Cancel), None);
    assert_eq!(worker_outcome_label(&ModelOutcome::Quit), None);
    assert_eq!(
        worker_outcome_label(&ModelOutcome::Save(serde_json::json!({}))),
        None,
        "every Save has the ack-free request-boundary path"
    );
    assert_eq!(
        worker_outcome_label(&ModelOutcome::SaveSessionOnly(serde_json::json!({}))),
        None
    );
    assert_eq!(
        worker_outcome_label(&ModelOutcome::ReloadEnv(
            Box::default(),
            "activated Env `demo`".into()
        )),
        Some("/env")
    );
}

/// Two custom providers so the provider list has an entry to switch to.
pub(super) fn config() -> Config {
    let mut config = Config {
        model: "openai/gpt-4o-mini".to_string(),
        provider: ProviderConfig {
            api_key: Some("placeholder".to_string()),
            ..Default::default()
        },
        ..Config::default()
    };
    config.providers.insert(
        "deepseek".to_string(),
        ProviderConfig {
            base_url: "https://example.invalid/v1".to_string(),
            api_key: Some("placeholder".to_string()),
            model: Some("deepseek-chat".to_string()),
            ..Default::default()
        },
    );
    config
}

/// One `handle_model_outcome` keystroke against a fresh runtime. Returns
/// `(flow, menu, config, chat, client changed, worker command)`. With
/// `expect_command` the worker side is driven concurrently (the command is
/// acknowledged with `Ok(())` so an idle dispatch completes); otherwise the
/// command channel is read BEFORE the sender drops, so "nothing was sent" is
/// distinguishable from "channel closed". `queue` is the session's model
/// switch queue the mid-turn path pushes onto.
#[allow(clippy::too_many_arguments)]
pub(super) async fn press(
    running: bool,
    key: KeyEvent,
    menu: Option<ModelMenu>,
    chat: ChatView,
    workdir: &std::path::Path,
    expect_command: bool,
    queue: &opencoder_session::ModelSwitchQueue,
) -> (
    LoopFlow,
    Option<ModelMenu>,
    Config,
    ChatView,
    bool,
    Option<UiCmd>,
) {
    let mut config = config();
    let mut menu = menu;
    let mut client: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let client_before = Arc::as_ptr(&client);
    let mut compaction_threshold = config.compaction.context_threshold;
    let mut context_limit = config.context_limit();
    let mut frame_ms = 25u64;
    let mut frame_ticker = tokio::time::interval(Duration::from_millis(frame_ms));
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel::<UiCmd>(64);
    let mut chat = chat;

    let outcome = handle_model_outcome(
        &mut menu,
        key,
        &mut client,
        &mut config,
        &mut compaction_threshold,
        &mut context_limit,
        &mut frame_ms,
        &mut frame_ticker,
        &cmd_tx,
        queue,
        &mut chat,
        workdir,
        None,
        running,
    );
    let (flow, command) = if expect_command {
        let (flow, command) = tokio::join!(outcome, async {
            let command = cmd_rx.recv().await.expect("worker command");
            match &command {
                UiCmd::ApplySession { ack, .. } | UiCmd::ReloadEnv { ack, .. } => {
                    ack.send(Ok(())).expect("completion receiver");
                }
                UiCmd::ReloadConfig { ack, .. } => {
                    ack.as_ref()
                        .expect("correlated reload")
                        .send(Ok(()))
                        .unwrap();
                }
                other => panic!("unexpected command: {other:?}"),
            }
            command
        });
        (flow, Some(command))
    } else {
        let flow = outcome.await;
        let command = match cmd_rx.try_recv() {
            Ok(command) => Some(command),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => panic!("sender dropped before the read"),
        };
        (flow, command)
    };
    (
        flow,
        menu,
        config,
        chat,
        !std::ptr::addr_eq(client_before, Arc::as_ptr(&client)),
        command,
    )
}

/// Enter arms the save-scope prompt (a local keystroke — still allowed
/// mid-turn); the `n` that confirms it never touches the worker command
/// channel: the session-only pick lands on the `ModelSwitchQueue`, outer
/// config / client / display selection stay unchanged until the runner's
/// `ModelOverrideApplied`, and the transient notice (not a marker) says when
/// the switch applies.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn session_only_switch_while_running_is_queued_and_committed_at_once() {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let workdir = tmp.path();
    let queue = opencoder_session::ModelSwitchQueue::default();
    let list = Some(ModelMenu::List(ProviderList::new(&config())));

    let (flow, menu, _, chat, _, command) = press(
        true,
        enter(),
        list,
        ChatView {
            agent: "act".into(),
            ..Default::default()
        },
        workdir,
        false,
        &queue,
    )
    .await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(
        menu.is_some(),
        "arming the prompt is local and stays allowed"
    );
    assert!(command.is_none());
    assert!(markers(&chat).is_empty(), "no busy marker for a local key");

    let n_key = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::empty());
    let (flow, menu, outer, chat, client_changed, command) =
        press(true, n_key, menu, chat, workdir, false, &queue).await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_none(), "the consumed prompt closes");
    assert!(
        command.is_none(),
        "mid-turn nothing reaches the serial worker channel: {command:?}"
    );
    assert_eq!(
        opencoder_session::pending_model_switches(&queue),
        1,
        "the Act pick is queued for the next LLM request boundary"
    );
    assert_eq!(
        opencoder_session::drain_round_boundaries(&queue)
            .into_iter()
            .map(|boundary| boundary.model_pick())
            .collect::<Vec<_>>(),
        vec![Some((
            ConfigMode::Act,
            "deepseek/deepseek-chat".to_string()
        ))]
    );
    assert_eq!(outer.model, "openai/gpt-4o-mini", "outer config untouched");
    assert_eq!(
        chat.model, "deepseek/deepseek-chat",
        "the title shows the pick at once: the next request uses it"
    );
    assert_eq!(
        chat.model_overrides
            .as_ref()
            .and_then(|o| o.get(ConfigMode::Act)),
        Some("deepseek/deepseek-chat")
    );
    assert_eq!(chat.pending_model_picks.len(), 1);
    assert!(!client_changed, "client untouched");
    // The "switched" hint is TRANSIENT UI (rendered by `flatten_with`), not a
    // transcript marker: it disappears with the pick once the verdict folds.
    let notices = notice_texts(&chat);
    assert_eq!(notices.len(), 1, "one transient notice: {notices:?}");
    assert!(
        notices[0].contains("[/model] Act switched (session only) \u{2192} deepseek/deepseek-chat"),
        "{notices:?}"
    );
    assert!(
        notices[0].contains("the next request uses it"),
        "{notices:?}"
    );
    assert!(!notices[0].contains("Shared"), "{notices:?}");
    assert!(
        markers(&chat).is_empty(),
        "a queued pick creates no marker: {:?}",
        markers(&chat)
    );
    assert!(
        !notices.iter().any(|line| line.contains("busy")),
        "{notices:?}"
    );

    // Idle again: the very same keystrokes go through to the worker, and the
    // queue stays untouched.
    let list = Some(ModelMenu::List(ProviderList::new(&config())));
    let (flow, menu, _, chat, _, command) =
        press(false, enter(), list, chat, workdir, false, &queue).await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_some(), "idle: arming the prompt");
    assert!(command.is_none());
    let (flow, menu, _, chat, _, command) =
        press(false, n_key, menu, chat, workdir, true, &queue).await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_none());
    assert!(
        matches!(
            &command,
            Some(UiCmd::ApplySession {
                selection: Some((ConfigMode::Act, model)),
                ..
            }) if model == "deepseek/deepseek-chat"
        ),
        "idle dispatch sends the Act ApplySession: {command:?}"
    );
    assert_eq!(
        opencoder_session::pending_model_switches(&queue),
        0,
        "idle picks never use the queue"
    );
    assert!(
        markers(&chat)
            .iter()
            .any(|line| line.contains("Act switched (session only)")),
        "idle dispatch reports the switch: {:?}",
        markers(&chat)
    );
}

/// The persisted `/model` Shared save (a list Save) while a turn runs: the
/// disk write is immediate, the reloaded config is handed to the session's
/// request-boundary queue, the ack-free `ReloadConfig` reconcile still goes
/// to the worker and the outer state commits at once — the title shows the
/// new model before the next request starts.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn shared_save_while_running_writes_disk_queues_and_commits() {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _isolation = opencoder_core::scoped_config_home(tmp.path().join("home"));
    let workdir = tmp.path().join("project");
    std::fs::create_dir_all(&workdir).unwrap();
    std::fs::write(
        workdir.join("opencoder.json"),
        serde_json::to_string(&config()).unwrap(),
    )
    .unwrap();
    let queue = opencoder_session::ModelSwitchQueue::default();
    let mut list = ProviderList::new(&config());
    list.confirm_save_default = Some(serde_json::json!({"model": "openai/after"}));
    let menu = Some(ModelMenu::List(list));

    let (flow, menu, outer, chat, client_changed, command) = press(
        true,
        enter(),
        menu,
        ChatView::default(),
        &workdir,
        false,
        &queue,
    )
    .await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_none(), "the consumed confirm dialog closes");
    assert!(
        matches!(
            &command,
            Some(UiCmd::ReloadConfig {
                scope: ConfigReloadScope::Full,
                ack: None,
                ..
            })
        ),
        "the turn-boundary reconcile is still queued without an ack: {command:?}"
    );
    let queued = opencoder_session::drain_round_boundaries(&queue);
    assert_eq!(queued.len(), 1, "one request-boundary change");
    assert!(
        queued[0].is_config_reload(),
        "the reload itself travels on the session queue"
    );
    assert_eq!(
        Config::load(&workdir).unwrap().model,
        "openai/after",
        "disk write is immediate"
    );
    assert_eq!(outer.model, "openai/after", "outer config commits at once");
    assert!(client_changed, "the outer client is rebuilt");
    assert_eq!(chat.model, "openai/after", "the title follows at once");
    // Mid-turn saves commit the display at once and show a TRANSIENT notice
    // (cleared by the runner's `ConfigReloadApplied`), not a marker.
    let notices = notice_texts(&chat);
    assert_eq!(notices.len(), 1, "one transient notice: {notices:?}");
    assert!(notices[0].contains("[/config] saved"), "{notices:?}");
    assert!(
        notices[0].contains("the next request uses it"),
        "{notices:?}"
    );
    assert!(
        !notices.iter().any(|line| line.contains("busy")),
        "{notices:?}"
    );
    assert!(
        chat.pending_config_notice.is_some(),
        "the save notice lives on the chat view"
    );
    let text = markers(&chat).join("\n");
    assert!(!text.contains("[/config] saved"), "{text}");
    assert!(!text.contains("busy"), "{text}");
}

/// The loop-top Env drain is not a keystroke: while a turn runs it neither
/// executes the pending command, sends anything nor posts a marker — the
/// command stays pending for the first idle iteration.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn drain_pending_env_while_running_keeps_command_pending() {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _isolation = opencoder_core::scoped_config_home(tmp.path().join("home"));
    let workdir = tmp.path();
    let mut config = config();
    let mut menu = Some(ModelMenu::Env(EnvMenu::with_command(
        workdir,
        EnvCommand::Activate("demo".into()),
    )));
    let mut client: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let mut compaction_threshold = config.compaction.context_threshold;
    let mut context_limit = config.context_limit();
    let mut frame_ms = 25u64;
    let mut frame_ticker = tokio::time::interval(Duration::from_millis(frame_ms));
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel::<UiCmd>(4);
    let mut chat = ChatView::default();

    let flow = drain_pending_env(
        &mut menu,
        &mut client,
        &mut config,
        &mut compaction_threshold,
        &mut context_limit,
        &mut frame_ms,
        &mut frame_ticker,
        &cmd_tx,
        &Default::default(),
        &mut chat,
        workdir,
        None,
        true,
    )
    .await;

    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(
        matches!(&menu, Some(ModelMenu::Env(m)) if m.has_pending()),
        "the Env command stays pending"
    );
    assert!(
        matches!(cmd_rx.try_recv(), Err(TryRecvError::Empty)),
        "no ReloadEnv / ReloadConfig while running"
    );
    assert!(markers(&chat).is_empty(), "no busy marker for the drain");
}

/// The Env menu's pending command executes (disk mutation) inside the key
/// handler — while a turn runs it is refused BEFORE that: the command stays
/// pending for the idle drain, nothing reaches the worker and the marker
/// names `/env`. (Without the pre-check the handler would have consumed the
/// command and reported an activation error instead.)
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn env_pending_command_while_running_is_refused_before_execution() {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _isolation = opencoder_core::scoped_config_home(tmp.path().join("home"));
    let workdir = tmp.path();
    let menu = Some(ModelMenu::Env(EnvMenu::with_command(
        workdir,
        EnvCommand::Activate("demo".into()),
    )));

    let (flow, menu, _, chat, _, command) = press(
        true,
        enter(),
        menu,
        ChatView::default(),
        workdir,
        false,
        &Default::default(),
    )
    .await;

    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(
        matches!(&menu, Some(ModelMenu::Env(m)) if m.has_pending()),
        "the command must not be consumed while a turn runs"
    );
    assert!(
        command.is_none(),
        "no ReloadEnv / ReloadConfig: {command:?}"
    );
    let text = markers(&chat).join("\n");
    assert!(text.contains("[/env] busy"), "{text}");
}

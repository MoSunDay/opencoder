//! Mid-turn `/config` Act/Plan generation save — the one persisted save that
//! stays available while a turn runs.
//!
//! The form writes the override to disk immediately, queues an ack-free
//! `ReloadConfig` the worker applies when the current turn ends and commits
//! the outer display state optimistically through the same
//! `commit_saved_config` as the idle path. The UI loop never waits on the
//! worker. When the command channel cannot take the reload (full or closed)
//! the disk write is kept but nothing is committed and the marker says so.
//! The persisted `/model` provider Save is still refused mid-turn (see
//! `config_busy_gate_tests`).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::config_busy_gate_tests::{config, markers, press};
use super::HOME_TEST_LOCK;
use crate::app::app_loop::*;
use crate::chat::ChatView;
use crate::model_menu::{ModeConfigForm, ModeField, ModeMenuKind, ModeSelection, ModelMenu};
use crate::worker::{ConfigReloadScope, UiCmd};
use opencoder_core::{Config, ConfigMode};
use opencoder_llm::{ChatStream, MockChatClient};

fn enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
}

fn project_dir(root: &Path) -> std::path::PathBuf {
    let workdir = root.join("project");
    std::fs::create_dir_all(&workdir).unwrap();
    std::fs::write(
        workdir.join("opencoder.json"),
        serde_json::to_string(&config()).unwrap(),
    )
    .unwrap();
    workdir
}

/// An Act generation form focused on Save with `max_tokens` set.
fn act_form(workdir: &Path, max_tokens: &str) -> ModelMenu {
    let selection = ModeSelection::new(
        Config::load(workdir).unwrap(),
        ConfigMode::Act,
        ModeMenuKind::Config,
        workdir,
        None,
    );
    let mut form = ModeConfigForm::new(selection, ConfigMode::Act);
    form.max_tokens_input = max_tokens.into();
    form.focus = ModeField::Save;
    ModelMenu::ModeConfig(form)
}

fn disk_act_max_tokens(workdir: &Path) -> serde_json::Value {
    let raw = std::fs::read_to_string(workdir.join("opencoder.json")).unwrap();
    serde_json::from_str::<serde_json::Value>(&raw).unwrap()["modes"]["act"]["max_tokens"].clone()
}

fn reloaded_max_tokens(command: &Option<UiCmd>) -> Option<Option<u64>> {
    match command {
        Some(UiCmd::ReloadConfig { config, .. }) => {
            Some(config.modes.act.as_ref().and_then(|mode| mode.max_tokens))
        }
        _ => None,
    }
}

/// Mid-turn Save: disk is written, the ack-free `ReloadConfig` (carrying the
/// reloaded config) is queued, the outer config / client commit at once, the
/// session model queue is untouched and the marker says when it applies.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn config_generation_save_while_running_writes_disk_queues_reload_and_commits() {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _isolation = opencoder_core::scoped_config_home(tmp.path().join("home"));
    let workdir = project_dir(tmp.path());
    let queue = opencoder_session::ModelSwitchQueue::default();

    let (flow, menu, outer, chat, client_changed, command) = press(
        true,
        enter(),
        Some(act_form(&workdir, "8192")),
        ChatView::default(),
        &workdir,
        false,
        &queue,
    )
    .await;

    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_none(), "the saved form closes");
    assert!(
        matches!(
            &command,
            Some(UiCmd::ReloadConfig {
                scope: ConfigReloadScope::Full,
                ack: None,
                ..
            })
        ),
        "an ack-free full reload is queued without waiting on the worker: {command:?}"
    );
    assert_eq!(reloaded_max_tokens(&command), Some(Some(8192)));
    assert_eq!(
        disk_act_max_tokens(&workdir),
        8192,
        "disk write is immediate"
    );
    assert_eq!(
        outer.modes.act.as_ref().and_then(|mode| mode.max_tokens),
        Some(8192),
        "outer config commits optimistically"
    );
    assert!(client_changed, "the outer client is rebuilt at once");
    assert_eq!(
        opencoder_session::pending_model_switches(&queue),
        0,
        "a config save never uses the model switch queue"
    );
    let text = markers(&chat).join("\n");
    assert!(text.contains("[/config] saved"), "{text}");
    assert!(
        text.contains("(applies when the current turn ends)"),
        "{text}"
    );
    assert!(!text.contains("busy"), "{text}");
}

enum Blocked {
    /// The bounded worker channel is saturated: `try_send` must not park.
    Full,
    /// The worker is gone: `try_send` reports a closed channel.
    Closed,
}

#[allow(clippy::await_holding_lock)]
async fn run_blocked_queue(blocked: Blocked, expected_detail: &str) {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _isolation = opencoder_core::scoped_config_home(tmp.path().join("home"));
    let workdir = project_dir(tmp.path());
    let mut outer = config();
    let mut menu = Some(act_form(&workdir, "8192"));
    let mut client: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let client_before = Arc::as_ptr(&client);
    let mut compaction_threshold = outer.compaction.context_threshold;
    let mut context_limit = outer.context_limit();
    let mut frame_ms = 25u64;
    let mut frame_ticker = tokio::time::interval(Duration::from_millis(frame_ms));
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel::<UiCmd>(1);
    let mut cmd_rx = Some(cmd_rx);
    match blocked {
        Blocked::Full => cmd_tx.try_send(UiCmd::Compact).unwrap(),
        Blocked::Closed => cmd_rx = None,
    }
    let mut chat = ChatView::default();

    let flow = handle_model_outcome(
        &mut menu,
        enter(),
        &mut client,
        &mut outer,
        &mut compaction_threshold,
        &mut context_limit,
        &mut frame_ms,
        &mut frame_ticker,
        &cmd_tx,
        &Default::default(),
        &mut chat,
        &workdir,
        None,
        true,
    )
    .await;

    assert!(matches!(flow, LoopFlow::Proceed));
    assert_eq!(
        disk_act_max_tokens(&workdir),
        8192,
        "the disk write precedes the queue attempt and is kept"
    );
    assert!(
        outer.modes.act.is_none(),
        "outer config is not committed: {:?}",
        outer.modes.act
    );
    assert!(
        std::ptr::addr_eq(client_before, Arc::as_ptr(&client)),
        "the outer client is not rebuilt"
    );
    if let Some(rx) = cmd_rx.as_mut() {
        assert!(
            matches!(rx.try_recv(), Ok(UiCmd::Compact)),
            "only the saturating command is in the channel"
        );
    }
    let text = markers(&chat).join("\n");
    assert!(text.contains(expected_detail), "{text}");
    assert!(text.contains("disk changes were saved"), "{text}");
    assert!(text.contains("live config was not refreshed"), "{text}");
}

#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn config_generation_save_while_running_with_full_channel_keeps_outer_unchanged() {
    run_blocked_queue(Blocked::Full, "reload not queued").await;
}

#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn config_generation_save_while_running_with_closed_channel_keeps_outer_unchanged() {
    run_blocked_queue(Blocked::Closed, "channel closed").await;
}

/// Idle keeps the correlated path: the reload carries an ack and the marker
/// does not mention a turn boundary.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn config_generation_save_while_idle_waits_for_the_worker_ack() {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _isolation = opencoder_core::scoped_config_home(tmp.path().join("home"));
    let workdir = project_dir(tmp.path());

    let (flow, menu, outer, chat, client_changed, command) = press(
        false,
        enter(),
        Some(act_form(&workdir, "4096")),
        ChatView::default(),
        &workdir,
        true,
        &Default::default(),
    )
    .await;

    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_none());
    assert!(
        matches!(
            &command,
            Some(UiCmd::ReloadConfig {
                scope: ConfigReloadScope::Full,
                ack: Some(_),
                ..
            })
        ),
        "idle saves keep the correlated ack: {command:?}"
    );
    assert_eq!(disk_act_max_tokens(&workdir), 4096);
    assert_eq!(
        outer.modes.act.as_ref().and_then(|mode| mode.max_tokens),
        Some(4096)
    );
    assert!(client_changed);
    let text = markers(&chat).join("\n");
    assert!(text.contains("[/config] saved"), "{text}");
    assert!(!text.contains("current turn ends"), "{text}");
}

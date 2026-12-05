//! dispatch_command tests for the agent-switch popup path (`/act`,
//! `/plan`, `/act_clear_context`).
//!
//! Guards two behaviors after the plan/act dual-mode removal (all agent
//! switching flows through the control-command prompt, short-circuited by
//! the runner at idle):
//! 1. From idle, dispatching one of the three commands submits the
//!    control-command text as a prompt (`UiCmd::Prompt`) after the usual
//!    `ResetCancel` preamble.
//! 2. While a turn is running, the busy gate refuses with the busy flash
//!    and sends nothing.
//!
//! Every path here that reaches a fire (`dispatch_popup` for `/act` and
//! `/plan`, the clear-context guard's helpers) registers a `sys_tokens_bg`
//! request in the process-wide shared slot, so the helpers hold
//! `test_slot_guard()`: a parallel slot-shape test could otherwise clear the
//! slot (or push a newer entry) between the request and an assertion.

use super::super::*;
use crate::chat::ChatBlock;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use opencoder_core::Config;
use opencoder_store::TursoStore;

mod act_clear;
mod act_clear_busy;
mod act_clear_fire_estimate;

/// Build a CommandMenu filtered to the given query.
fn menu_for(query: &str) -> Option<CommandMenu> {
    let mut cm = CommandMenu::new();
    cm.paste(query);
    Some(cm)
}

/// Typing the complete command selects /act without navigating other matches.
fn menu_for_act() -> Option<CommandMenu> {
    menu_for("act")
}

fn enter_key() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
}

/// Drain the first real UiCmd from cmd_rx, skipping the ResetCancel preamble
/// that start_turn always sends first.
fn drain_cmd(cmd_rx: &mut mpsc::Receiver<UiCmd>) -> UiCmd {
    let first = cmd_rx.try_recv().unwrap();
    assert!(
        matches!(first, UiCmd::ResetCancel(_, _)),
        "expected ResetCancel preamble, got wrong variant"
    );
    cmd_rx.try_recv().unwrap()
}

/// Shared harness: dispatch the popup's highlighted command with Enter.
/// Holds `test_slot_guard()` for the whole dispatch: a `/act` or `/plan`
/// popup fires the mode switch, which requests the `[tok cost]` estimate in
/// the shared slot (see the module docs).
#[allow(clippy::too_many_arguments)]
async fn dispatch_popup(
    command_menu: &mut Option<CommandMenu>,
    chat: &mut ChatView,
    running: bool,
    agent: &str,
) -> (
    LoopFlow,
    mpsc::Receiver<UiCmd>,
    bool,
    Option<crate::clear_confirm::ClearConfirm>,
    Option<(String, u32)>,
    Vec<String>,
) {
    let _slot = crate::sys_tokens_bg::test_slot_guard().lock().await;
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mut running = running;
    let mut follow = true;
    let mut task_picker = None;
    let mut model_menu = None;
    let mut mcp_menu: Option<crate::mcp_menu::McpMenu> = None;
    let mut cache_salt_menu = None;
    let mut input = String::new();
    let mut cursor_idx = 0usize;
    let mut config = Config::default();
    let workdir = std::path::Path::new(".");
    let mut mode_flash: Option<(String, u32)> = None;
    let mut sys_tokens = 0u64;
    let (cmd_tx, cmd_rx) = mpsc::channel::<UiCmd>(64);
    let (sidecar_tx, _sidecar_rx) = mpsc::channel::<crate::sidecar_ui::SidecarCmd>(8);
    let mut cancel = CancellationToken::new();
    let mut turn_gen = 0u64;
    let mut clear_confirm: Option<crate::clear_confirm::ClearConfirm> = None;

    let flow = dispatch_command(
        command_menu,
        enter_key(),
        &cmd_tx,
        &mut cancel,
        &mut turn_gen,
        chat,
        &sidecar_tx,
        &mut running,
        &mut follow,
        &store,
        "test",
        &mut task_picker,
        &mut model_menu,
        &mut mcp_menu,
        &mut None,
        &mut None,
        &mut cache_salt_menu,
        &mut None,
        agent,
        &mut input,
        &mut cursor_idx,
        &mut config,
        workdir,
        &mut mode_flash,
        0,
        &mut sys_tokens,
        &mut None,
        &mut None,
        &mut clear_confirm,
        &mut None,
        &mut None,
    )
    .await;
    let chat_markers = marker_texts(chat);
    (
        flow,
        cmd_rx,
        running,
        clear_confirm,
        mode_flash,
        chat_markers,
    )
}

/// Marker lines currently in the chat, as flat strings (assert helper).
fn marker_texts(chat: &ChatView) -> Vec<String> {
    chat.blocks
        .iter()
        .filter_map(|b| match b {
            ChatBlock::Marker(lines) => {
                Some(lines.iter().map(|l| l.to_string()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .flatten()
        .collect()
}

/// `/plan` from idle submits the control-command prompt (regardless of
/// the previous agent — switching is now prompt-driven only).
#[tokio::test]
async fn slash_plan_from_idle_submits_prompt() {
    for prev_agent in ["act", "plan", ""] {
        let mut chat = ChatView {
            agent: prev_agent.into(),
            ..Default::default()
        };
        let mut menu = menu_for("plan");
        let (flow, mut cmd_rx, running, ..) =
            dispatch_popup(&mut menu, &mut chat, false, "act").await;
        assert!(matches!(flow, LoopFlow::Proceed));
        assert!(running, "the switch turn starts immediately from idle");
        match drain_cmd(&mut cmd_rx) {
            UiCmd::Prompt(text, _) => assert_eq!(text, "/plan"),
            other => panic!("expected Prompt(/plan), got {other:?}"),
        }
    }
}

/// `/act` from idle likewise submits the prompt.
#[tokio::test]
async fn slash_act_from_idle_submits_prompt() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut menu = menu_for_act();
    let (flow, mut cmd_rx, running, ..) = dispatch_popup(&mut menu, &mut chat, false, "plan").await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(running, "the switch turn starts immediately from idle");
    match drain_cmd(&mut cmd_rx) {
        UiCmd::Prompt(text, _) => assert_eq!(text, "/act"),
        other => panic!("expected Prompt(/act), got {other:?}"),
    }
}

/// `/plan` while running is refused outright: the busy flash
/// ("任务运行中不可切换状态") is set, no command is sent to the worker,
/// `running` stays true, and nothing queues — a mode switch never lands
/// mid-flight and is never deferred to a boundary.
#[tokio::test]
async fn slash_plan_while_running_refuses_with_busy_flash() {
    let mut chat = ChatView::default();
    let mut menu = menu_for("plan");
    let (flow, mut cmd_rx, running, _, mode_flash, _) =
        dispatch_popup(&mut menu, &mut chat, true, "act").await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(running, "running must stay true (turn still active)");
    let flash = mode_flash.expect("the busy refusal flash must be set");
    assert!(
        flash.0.contains("任务运行中不可切换状态"),
        "flash must name the refusal; got {:?}",
        flash.0
    );
    assert!(
        cmd_rx.try_recv().is_err(),
        "no command should be sent while running"
    );
    assert!(
        !chat
            .blocks
            .iter()
            .any(|b| matches!(b, ChatBlock::Marker(_))),
        "the refusal is a status flash, not a transcript marker"
    );
}

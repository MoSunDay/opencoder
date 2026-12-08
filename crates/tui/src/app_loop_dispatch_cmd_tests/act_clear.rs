//! `/act_clear_context` dispatch under the admission gate
//! (`clear_confirm::gate`: plan mode, no parent turn in flight). The popup
//! arms the countdown guard (misop protection) instead of firing outright —
//! only from an idle plan session; while a turn runs the arm is refused with
//! the shared busy flash, in act mode with the plan-mode flash. Firing
//! (expiry or manual confirm) re-checks the gate and, when admitted, starts
//! the canonical control-command prompt turn; a plan session converges to
//! act with one extra `AgentSwitch` (see `tests/act_clear_context_fold.rs`).
use super::*;

/// Drive `handle_confirm_key` with the loop state a test inspects afterwards
/// (`running`, `cancelled`, the flash, the body-refresh flag, the composer);
/// the remaining plumbing (queue mirrors, admission state, child handles,
/// tokens) is fresh per press and discarded. Returns the cmd/admit receivers
/// so a test can assert what the press did or did not send.
#[allow(clippy::too_many_arguments)]
async fn press_confirm_key(
    clear_confirm: &mut Option<crate::clear_confirm::ClearConfirm>,
    k: KeyEvent,
    chat: &mut ChatView,
    running: &mut bool,
    cancelled: &mut bool,
    mode_flash: &mut Option<(String, u32)>,
    body_pending: &mut bool,
    input: &mut String,
    cursor_idx: &mut usize,
) -> (
    mpsc::Receiver<UiCmd>,
    mpsc::Receiver<crate::queue_admitter::AdmitReq>,
) {
    let mut undo_state = crate::undo::UndoState::default();
    let mut follow = false;
    let mut sys_tokens = 0u64;
    let mut history: Vec<String> = Vec::new();
    let mut hist_idx = None;
    let mut queue_items: Vec<(i64, String)> = Vec::new();
    let mut pending_images: Vec<(String, String)> = Vec::new();
    let mut admit_st = crate::queue_admitter::AdmitUiState::default();
    let (admit_tx, admit_rx) = mpsc::channel(8);
    let (cmd_tx, cmd_rx) = mpsc::channel::<UiCmd>(64);
    let mut cancel = CancellationToken::new();
    let mut turn_gen = 0u64;
    let mut child_runtime = crate::worker::ChildRuntimeHandles {
        cancels: Default::default(),
        turn_cancels: Default::default(),
        steer_gates: Default::default(),
        model_switches: Default::default(),
    };
    crate::app::app_loop::handle_confirm_key(
        clear_confirm,
        k,
        input,
        cursor_idx,
        &mut undo_state,
        chat,
        &cmd_tx,
        &mut cancel,
        &mut turn_gen,
        running,
        &mut follow,
        &mut sys_tokens,
        mode_flash,
        0,
        std::path::Path::new("."),
        &admit_tx,
        &mut admit_st,
        &mut queue_items,
        &mut pending_images,
        "test",
        &mut history,
        &mut hist_idx,
        &mut child_runtime,
        cancelled,
        body_pending,
    )
    .await;
    (cmd_rx, admit_rx)
}

/// What a fire leaves behind for a test to inspect: the flow, post-fire
/// `running`, the cmd/admit receivers, the flash, the body-refresh flag,
/// the history and the `[tok cost]` slot as the fire itself left it (before
/// the ticker lands the deferred estimate).
type FireOutcome = (
    LoopFlow,
    bool,
    mpsc::Receiver<UiCmd>,
    mpsc::Receiver<crate::queue_admitter::AdmitReq>,
    Option<(String, u32)>,
    bool,
    Vec<String>,
    u64,
);

/// Fire an armed guard through `fire_clear_confirm` with the usual loop
/// state, `chat` / `running` as given. The fire registers a `sys_tokens_bg`
/// request in the process-wide shared slot, so the whole helper holds
/// `test_slot_guard()`: a concurrent slot-shape test could otherwise clear
/// the slot or make this push the newest entry mid-assertion. A test that
/// must keep the slot pinned across its own waits holds the guard itself
/// and calls [`fire_armed_locked`].
async fn fire_armed(
    cc: crate::clear_confirm::ClearConfirm,
    chat: &mut ChatView,
    running: bool,
) -> FireOutcome {
    let _slot = crate::sys_tokens_bg::test_slot_guard().lock().await;
    fire_armed_locked(cc, chat, running).await
}

/// [`fire_armed`] without taking the slot guard: the caller already holds
/// `test_slot_guard()` (the guard is not reentrant — never call both).
pub(super) async fn fire_armed_locked(
    cc: crate::clear_confirm::ClearConfirm,
    chat: &mut ChatView,
    running: bool,
) -> FireOutcome {
    let mut running = running;
    let mut follow = false;
    let mut sys_tokens = 0u64;
    let mut mode_flash: Option<(String, u32)> = None;
    let mut history: Vec<String> = Vec::new();
    let mut hist_idx = None;
    let mut queue_items: Vec<(i64, String)> = Vec::new();
    let mut pending_images: Vec<(String, String)> = Vec::new();
    let mut admit_st = crate::queue_admitter::AdmitUiState::default();
    let (admit_tx, admit_rx) = mpsc::channel(8);
    let (cmd_tx, cmd_rx) = mpsc::channel::<UiCmd>(64);
    let mut cancel = CancellationToken::new();
    let mut turn_gen = 0u64;
    let mut body_pending = false;
    let flow = crate::app::app_loop::fire_clear_confirm(
        cc,
        &cmd_tx,
        &mut cancel,
        &mut turn_gen,
        &mut running,
        &mut follow,
        chat,
        &mut sys_tokens,
        &mut mode_flash,
        0,
        std::path::Path::new("."),
        &admit_tx,
        &mut admit_st,
        &mut queue_items,
        &mut pending_images,
        "test",
        &mut history,
        &mut hist_idx,
        &mut body_pending,
    )
    .await;
    (
        flow,
        running,
        cmd_rx,
        admit_rx,
        mode_flash,
        body_pending,
        history,
        sys_tokens,
    )
}

/// Arm through the real gate from an idle plan session; the guard must be
/// admitted (`Some(true)`) before a test flips the loop state.
fn arm_idle_plan(confirm: &mut Option<crate::clear_confirm::ClearConfirm>, chat: &mut ChatView) {
    let mut flash = None;
    assert_eq!(
        crate::clear_confirm::arm_or_refuse(
            confirm,
            chat,
            &mut flash,
            0,
            false,
            crate::clear_confirm::CLEAR_CONTEXT_CMD,
            None,
        ),
        Some(true),
        "an idle plan session arms through the gate"
    );
}

/// Popup dispatch of the clear-context command from an idle plan session
/// arms the guard: no UiCmd is sent, the countdown chip is up, and the
/// transcript gets exactly one countdown marker (no seed echo, no key
/// affordances).
#[tokio::test]
async fn slash_clear_context_arms_countdown_guard() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut menu = menu_for("clear");
    let (flow, mut cmd_rx, running, confirm, flash, markers, ..) =
        dispatch_popup(&mut menu, &mut chat, false, "plan").await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(!running, "arming must not start a turn");
    assert!(
        cmd_rx.try_recv().is_err(),
        "arming must not send any command"
    );
    let cc = confirm.expect("the guard must be armed");
    assert_eq!(cc.rest, None);
    let (chip, _) = flash.expect("countdown chip must be raised");
    assert!(chip.contains("之后仅保留计划并执行"), "chip: {chip}");
    assert_eq!(
        markers.len(),
        1,
        "exactly one countdown marker: {markers:?}"
    );
    assert!(
        markers[0].contains("5s 之后仅保留计划并执行"),
        "countdown marker: {:?}",
        markers[0]
    );
}

/// In act mode the popup never arms — the fold is a plan-mode affordance;
/// the plan-mode flash names the refusal and nothing is sent.
#[tokio::test]
async fn slash_clear_context_in_act_mode_refuses_with_mode_flash() {
    let mut chat = ChatView {
        agent: "act".into(),
        ..Default::default()
    };
    let mut menu = menu_for("clear");
    let (flow, mut cmd_rx, running, confirm, mode_flash, markers) =
        dispatch_popup(&mut menu, &mut chat, false, "act").await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(!running, "a refusal must not start a turn");
    assert!(confirm.is_none(), "act mode must not arm the guard");
    assert!(cmd_rx.try_recv().is_err(), "no command should be sent");
    let flash = mode_flash.expect("the plan-mode refusal flash must be set");
    assert!(
        flash.0.contains("plan 模式空闲时"),
        "flash must name the plan-mode gate; got {:?}",
        flash.0
    );
    assert!(
        markers.is_empty(),
        "the refusal is a status flash, not a transcript marker: {markers:?}"
    );
}

/// While a turn runs the popup is refused by the gate: the shared busy flash
/// is raised, nothing arms, nothing is sent and `running` is untouched.
#[tokio::test]
async fn slash_clear_context_while_running_refuses_with_busy_flash() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut menu = menu_for("clear");
    let (flow, mut cmd_rx, running, confirm, mode_flash, markers) =
        dispatch_popup(&mut menu, &mut chat, true, "plan").await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(running, "running must stay true (turn still active)");
    assert!(confirm.is_none(), "a running turn must never arm the guard");
    assert!(
        cmd_rx.try_recv().is_err(),
        "no command should be sent while running"
    );
    let flash = mode_flash.expect("the busy refusal flash must be set");
    assert!(
        flash.0.contains("运行中"),
        "flash must name the busy refusal; got {:?}",
        flash.0
    );
    assert!(
        markers.is_empty(),
        "the refusal is a status flash, not a transcript marker: {markers:?}"
    );
}

/// Firing the guard from an idle plan session submits the canonical
/// control-command prompt and starts the turn (mirrors the mode-switch Run
/// arm); ↑ recalls the fired command.
#[tokio::test]
async fn fired_guard_submits_canonical_prompt_when_idle() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let (flow, running, mut cmd_rx, mut admit_rx, _, body_pending, history, _) = fire_armed(
        crate::clear_confirm::arm(Some("finish the summary".into()), None),
        &mut chat,
        false,
    )
    .await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(running, "the clear turn starts from idle");
    match drain_cmd(&mut cmd_rx) {
        UiCmd::Prompt(text, _) => {
            assert_eq!(text, "/act_clear_context finish the summary")
        }
        other => panic!("expected compound Prompt, got {other:?}"),
    }
    assert!(admit_rx.try_recv().is_err(), "idle fire must not queue");
    // The fire changed the transcript body (echo + fresh turn): the display
    // cache must refresh on this loop turn, not behind the body ticker.
    assert!(
        body_pending,
        "idle fire marks the body dirty for an immediate re-cache"
    );
    assert_eq!(
        history,
        vec!["/act_clear_context finish the summary".to_string()],
        "↑ recalls the fired command"
    );
    assert_eq!(
        chat.pending_turn_echo.as_deref(),
        Some("finish the summary"),
        "the echo is remembered for the TranscriptReset rebuild"
    );
    // And the rebuild itself keeps that boundary: replay the reset path
    // directly and confirm the tail echo still renders below the new view.
    {
        let store: Arc<dyn Store> =
            Arc::new(opencoder_store::TursoStore::open_memory().await.unwrap());
        store
            .create_session(&opencoder_store::SessionMeta {
                id: "test".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        crate::session_ui::rebuild_after_reset(&mut chat, &[], &store, "test").await;
        assert!(
            chat.blocks
                .iter()
                .any(|b| matches!(b, ChatBlock::User { rendered }
                if rendered.iter().any(|l| l.to_string().contains("finish the summary")))),
            "the rebuilt view still opens the new turn with the User boundary"
        );
    }
}

/// Expiry after a turn was kicked off (idle rekick) hits the fire-time
/// re-check: nothing fires, nothing is admitted, no queued or interrupted
/// marker — the in-flight turn is untouched and the busy flash says why.
#[tokio::test]
async fn expired_guard_refuses_when_running() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut confirm = None;
    arm_idle_plan(&mut confirm, &mut chat);
    let (flow, running, mut cmd_rx, mut admit_rx, mode_flash, _, markers, _) =
        fire_armed(confirm.take().unwrap(), &mut chat, true).await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(running, "the in-flight turn stays untouched");
    assert!(
        cmd_rx.try_recv().is_err(),
        "a refused fire must not start a new turn"
    );
    assert!(
        admit_rx.try_recv().is_err(),
        "a refused fire must not queue"
    );
    assert!(
        markers
            .iter()
            .all(|m| !m.contains("[clear] 已排队") && !m.contains("[interrupted]")),
        "no queued or interrupted marker; markers: {markers:?}"
    );
    let flash = mode_flash.expect("the busy refusal flash must be set");
    assert!(
        flash.0.contains("运行中"),
        "flash must name the busy refusal; got {:?}",
        flash.0
    );
}

/// The gate is re-checked at fire time: a guard armed in plan mode whose
/// session left plan mode before the window elapsed must not fold — the
/// plan-mode flash names the refusal and nothing fires.
#[tokio::test]
async fn fire_recheck_refuses_when_mode_left_plan_while_armed() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut confirm = None;
    arm_idle_plan(&mut confirm, &mut chat);
    chat.agent = "act".into(); // the mode moved on while armed
    let (flow, running, mut cmd_rx, _, mode_flash, _, history, _) =
        fire_armed(confirm.take().unwrap(), &mut chat, false).await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(!running, "a refused fire must not start a turn");
    assert!(cmd_rx.try_recv().is_err(), "no Prompt may be sent");
    assert_eq!(
        history,
        vec!["/act_clear_context".to_string()],
        "a refused fire must keep the command text reachable with ↑"
    );
    let flash = mode_flash.expect("the plan-mode refusal flash must be set");
    assert!(
        flash.0.contains("plan 模式空闲时"),
        "flash must name the plan-mode gate; got {:?}",
        flash.0
    );
}

/// Manual confirmation while a parent turn runs (second Shift+Tab / Enter on
/// a guard armed before the turn started) is refused by the fire-time
/// re-check like the expiry: no interrupt, no cancelled flag, no Prompt —
/// the arm is consumed and the busy flash names the refusal.
#[tokio::test]
async fn manual_confirm_while_running_refuses_without_interrupt() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut clear_confirm = None;
    let mut mode_flash: Option<(String, u32)> = None;
    let mut input = String::new();
    let mut cursor_idx = 0;
    let mut running = false;
    let mut cancelled = false;
    let mut body_pending = false;

    crate::clear_confirm::engage(
        &mut clear_confirm,
        &mut chat,
        &mut mode_flash,
        0,
        Some("finish the summary".into()),
        None,
    );
    assert!(!running, "armed from idle");
    // A turn is kicked off while the guard is armed (idle rekick).
    running = true;

    let backtab = KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE);
    let (mut cmd_rx, mut admit_rx) = press_confirm_key(
        &mut clear_confirm,
        backtab,
        &mut chat,
        &mut running,
        &mut cancelled,
        &mut mode_flash,
        &mut body_pending,
        &mut input,
        &mut cursor_idx,
    )
    .await;

    assert!(
        clear_confirm.is_none(),
        "the manual confirm consumes the arm"
    );
    assert!(
        !cancelled,
        "a running turn is never interrupted into a fold"
    );
    assert!(running, "the in-flight turn stays the running turn");
    assert!(cmd_rx.try_recv().is_err(), "refused: no Prompt is sent");
    assert!(admit_rx.try_recv().is_err(), "refused: nothing queues");
    let markers = marker_texts(&chat);
    assert!(
        markers.iter().all(|m| !m.contains("[interrupted]")),
        "no interrupted marker; markers: {markers:?}"
    );
    let flash = mode_flash.expect("the busy refusal flash must be set");
    assert!(
        flash.0.contains("运行中"),
        "flash must name the busy refusal; got {:?}",
        flash.0
    );
}

/// Shift+Tab and typing the command are ONE path: every spelling parses to
/// [`SlashAction::ClearContext`], the canonical string round-trips through
/// `control_cmd_string`, and the compound tail survives `head_rest`.
#[test]
fn backtab_and_typed_clear_context_are_one_path() {
    use crate::clear_confirm::{head_rest, CLEAR_CONTEXT_CMD};
    use crate::command::{control_cmd_string, parse, SlashAction};

    // Every spelling the UI can produce parses to the same action.
    assert_eq!(parse(CLEAR_CONTEXT_CMD), Some(SlashAction::ClearContext));
    assert_eq!(parse("/clear_context"), Some(SlashAction::ClearContext));
    assert_eq!(parse("/act_clear_context"), Some(SlashAction::ClearContext));

    // The canonical submitted text is the runner's ClearContext control
    // command and round-trips.
    assert_eq!(
        control_cmd_string(&SlashAction::ClearContext),
        Some(CLEAR_CONTEXT_CMD)
    );

    // A Shift+Tab with a draft forwards it as the compound rest of the SAME
    // command — equivalent to typing "/act_clear_context <draft>".
    let typed = format!("{CLEAR_CONTEXT_CMD} finish the summary");
    let (cmd, rest) = opencoder_session::split_control_prefix(&typed).expect("compound must parse");
    assert!(matches!(cmd, opencoder_session::ControlCmd::ClearContext));
    assert_eq!(rest, Some("finish the summary".into()));
    assert_eq!(
        head_rest("/clear_context legacy tail"),
        Some(Some("legacy tail".into()))
    );
}

/// Esc on the armed guard must drop the countdown chip itself: idle freezes
/// `anim_tick` once the guard is gone, so a leftover mode-flash would be
/// pinned on screen forever — the cancel path has to clear it explicitly.
#[tokio::test]
async fn esc_cancel_drops_countdown_chip() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut clear_confirm = None;
    let mut mode_flash: Option<(String, u32)> = None;
    let mut input = String::from("draft text");
    let mut cursor_idx = input.len();
    let mut running = false;
    let mut cancelled = false;
    let mut body_pending = false;

    crate::clear_confirm::engage(
        &mut clear_confirm,
        &mut chat,
        &mut mode_flash,
        0,
        None,
        Some("draft text".into()),
    );
    assert!(clear_confirm.is_some(), "the guard must be armed");
    assert!(mode_flash.is_some(), "countdown chip must be raised");

    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let (mut cmd_rx, _) = press_confirm_key(
        &mut clear_confirm,
        esc,
        &mut chat,
        &mut running,
        &mut cancelled,
        &mut mode_flash,
        &mut body_pending,
        &mut input,
        &mut cursor_idx,
    )
    .await;

    assert!(mode_flash.is_none(), "the countdown chip must be gone");
    assert!(clear_confirm.is_none(), "the guard must be torn down");
    assert!(
        chat.blocks
            .iter()
            .any(|b| matches!(b, ChatBlock::Marker(lines)
        if lines.iter().any(|l| l.to_string().contains("已取消（回撤）")))),
        "a cancel (回撤) marker must be pushed; blocks: {:?}",
        chat.blocks
    );
    assert_eq!(input, "draft text", "the draft must be restored");
    assert_eq!(cursor_idx, input.len(), "cursor sits at the draft end");
    assert!(
        cmd_rx.try_recv().is_err(),
        "cancel must not send any command"
    );
    assert!(
        body_pending,
        "the cancel marker marks the body dirty for an immediate re-cache"
    );
}

/// A submission (Enter) during the live countdown fires immediately instead
/// of waiting out the 5s window, folding the composer text typed during the
/// window into the compound rest, and clearing the composer.
#[tokio::test]
async fn enter_with_typed_text_fires_merged_rest_now() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut clear_confirm = None;
    let mut mode_flash: Option<(String, u32)> = None;
    let mut input = String::new();
    let mut cursor_idx = 0;
    let mut running = false;
    let mut cancelled = false;
    let mut body_pending = false;

    crate::clear_confirm::engage(
        &mut clear_confirm,
        &mut chat,
        &mut mode_flash,
        0,
        Some("then run checks".into()),
        None,
    );

    // Type the task into the live composer during the window, then submit.
    for c in "and lint".chars() {
        let k = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        press_confirm_key(
            &mut clear_confirm,
            k,
            &mut chat,
            &mut running,
            &mut cancelled,
            &mut mode_flash,
            &mut body_pending,
            &mut input,
            &mut cursor_idx,
        )
        .await;
    }
    assert!(clear_confirm.is_some(), "typing must not disturb the arm");
    assert_eq!(input, "and lint", "the typed task sits in the composer");
    assert!(!running, "no turn may start before the submission");

    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let (mut cmd_rx, mut admit_rx) = press_confirm_key(
        &mut clear_confirm,
        enter,
        &mut chat,
        &mut running,
        &mut cancelled,
        &mut mode_flash,
        &mut body_pending,
        &mut input,
        &mut cursor_idx,
    )
    .await;

    assert!(clear_confirm.is_none(), "the guard must be consumed");
    assert!(running, "the submission fires immediately from idle");
    assert_eq!(input, "", "the fired composer text must be consumed");
    match drain_cmd(&mut cmd_rx) {
        UiCmd::Prompt(text, _) => assert_eq!(
            text, "/act_clear_context then run checks and lint",
            "armed rest + typed text travel as one compound command"
        ),
        other => panic!("expected compound Prompt, got {other:?}"),
    }
    assert!(admit_rx.try_recv().is_err(), "idle fire must not queue");
}

/// Re-typing the clear-context command during the countdown supersedes the
/// armed rest — the newest submission's tail wins.
#[tokio::test]
async fn retyped_clear_command_supersedes_armed_rest() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut clear_confirm = None;
    let mut mode_flash: Option<(String, u32)> = None;
    let mut input = String::new();
    let mut cursor_idx = 0;
    let mut running = false;
    let mut cancelled = false;
    let mut body_pending = false;

    crate::clear_confirm::engage(
        &mut clear_confirm,
        &mut chat,
        &mut mode_flash,
        0,
        Some("stale rest".into()),
        None,
    );

    for c in "/act_clear_context fresh".chars() {
        let k = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        press_confirm_key(
            &mut clear_confirm,
            k,
            &mut chat,
            &mut running,
            &mut cancelled,
            &mut mode_flash,
            &mut body_pending,
            &mut input,
            &mut cursor_idx,
        )
        .await;
    }
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let (mut cmd_rx, _) = press_confirm_key(
        &mut clear_confirm,
        enter,
        &mut chat,
        &mut running,
        &mut cancelled,
        &mut mode_flash,
        &mut body_pending,
        &mut input,
        &mut cursor_idx,
    )
    .await;

    assert!(clear_confirm.is_none());
    match drain_cmd(&mut cmd_rx) {
        UiCmd::Prompt(text, _) => assert_eq!(
            text, "/act_clear_context fresh",
            "the re-typed command's tail supersedes the armed rest"
        ),
        other => panic!("expected canonical Prompt, got {other:?}"),
    }
}

/// A second Shift+Tab while the countdown is armed confirms immediately —
/// the chord that armed the guard doubles as its confirm, firing the armed
/// rest (no typed text to merge) as the canonical prompt.
#[tokio::test]
async fn shift_tab_repress_fires_armed_guard_now() {
    let mut chat = ChatView {
        agent: "plan".into(),
        ..Default::default()
    };
    let mut clear_confirm = None;
    let mut mode_flash: Option<(String, u32)> = None;
    let mut input = String::new();
    let mut cursor_idx = 0;
    let mut running = false;
    let mut cancelled = false;
    let mut body_pending = false;

    crate::clear_confirm::engage(
        &mut clear_confirm,
        &mut chat,
        &mut mode_flash,
        0,
        Some("finish the summary".into()),
        None,
    );

    let backtab = KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE);
    let (mut cmd_rx, _) = press_confirm_key(
        &mut clear_confirm,
        backtab,
        &mut chat,
        &mut running,
        &mut cancelled,
        &mut mode_flash,
        &mut body_pending,
        &mut input,
        &mut cursor_idx,
    )
    .await;

    assert!(clear_confirm.is_none(), "the re-press must consume the arm");
    assert_eq!(input, "", "the confirm chord must not edit");
    match drain_cmd(&mut cmd_rx) {
        UiCmd::Prompt(text, _) => assert_eq!(
            text, "/act_clear_context finish the summary",
            "the armed rest fires verbatim as the canonical prompt"
        ),
        other => panic!("expected canonical Prompt, got {other:?}"),
    }
}

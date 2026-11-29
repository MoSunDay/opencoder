//! Admission-gate tests for the clear-context fold (`gate` /
//! `refusal_flash` / `is_clear_context` / `arm_or_refuse` / `fire_refusal`).
//! Split from `clear_confirm.rs` to keep files within the iteration caps.

use super::*;

/// Build a view for `agent` (the default `ChatView` carries an empty agent).
fn view(agent: &str) -> ChatView {
    ChatView {
        agent: agent.into(),
        ..Default::default()
    }
}

#[test]
fn gate_matrix() {
    assert_eq!(gate(false, "plan"), ClearGate::Arm);
    assert_eq!(gate(true, "plan"), ClearGate::RefuseRunning);
    assert_eq!(gate(false, "act"), ClearGate::RefuseMode);
    // Running takes precedence over the mode check.
    assert_eq!(gate(true, "act"), ClearGate::RefuseRunning);
    assert_eq!(gate(false, "reviewer"), ClearGate::RefuseMode);
}

#[test]
fn refusal_flash_running_reuses_shared_busy_flash() {
    let (text, tick) = refusal_flash(ClearGate::RefuseRunning, 11);
    assert_eq!((text, tick), crate::app_helpers::mode_switch_busy_flash(11));
    let (text, tick) = refusal_flash(ClearGate::RefuseMode, 12);
    assert!(text.contains("plan 模式空闲时"), "flash: {text}");
    assert!(text.starts_with('\u{26a0}'), "flash: {text}");
    assert_eq!(tick, 12);
}

#[test]
fn is_clear_context_covers_both_spellings_and_compound() {
    for text in [
        "/act_clear_context",
        "/clear_context",
        "/act_clear_context review",
        "/clear_context review",
    ] {
        assert!(
            is_clear_context(text),
            "{text} must be a clear-context command"
        );
    }
    for text in [
        "/act",
        "/plan",
        "/act_clear_contextx",
        "please clear_context",
    ] {
        assert!(!is_clear_context(text), "{text} must not match");
    }
}

#[test]
fn arm_or_refuse_refuses_without_arming() {
    let mut cc: Option<ClearConfirm> = None;
    let mut flash: Option<(String, u32)> = None;

    // Running parent in plan mode: refused with the shared busy flash.
    let mut chat = view("plan");
    assert_eq!(
        arm_or_refuse(
            &mut cc,
            &mut chat,
            &mut flash,
            7,
            true,
            "/act_clear_context",
            Some("draft".into())
        ),
        Some(false)
    );
    assert!(cc.is_none(), "a refused arm must not arm");
    let (text, tick) = flash.expect("the running refusal raises a flash");
    assert!(text.contains("运行中"), "flash: {text}");
    assert_eq!(tick, 7);
    assert!(
        chat.blocks.is_empty(),
        "a refused arm must not echo a countdown marker"
    );

    // Idle act session: refused with the fixed plan-mode text.
    let mut chat = view("act");
    let mut flash = None;
    assert_eq!(
        arm_or_refuse(
            &mut cc,
            &mut chat,
            &mut flash,
            8,
            false,
            "/clear_context tail",
            Some("draft".into())
        ),
        Some(false)
    );
    assert!(cc.is_none(), "a refused arm must not arm");
    let (text, _) = flash.expect("the mode refusal raises a flash");
    assert!(text.contains("plan 模式空闲时"), "flash: {text}");
    assert!(chat.blocks.is_empty());

    // Idle plan session: armed with the compound tail and the draft.
    let mut chat = view("plan");
    let mut flash = None;
    assert_eq!(
        arm_or_refuse(
            &mut cc,
            &mut chat,
            &mut flash,
            9,
            false,
            "/act_clear_context tail",
            Some("draft".into())
        ),
        Some(true)
    );
    let armed = cc.expect("an idle plan session arms");
    assert_eq!(armed.rest.as_deref(), Some("tail"));
    assert_eq!(armed.restore_draft.as_deref(), Some("draft"));
    let (chip, tick) = flash.expect("arming raises the countdown chip");
    assert!(chip.contains("之后仅保留计划并执行"), "chip: {chip}");
    assert_eq!(tick, 9);
    assert_eq!(chat.blocks.len(), 1, "exactly one countdown marker");
}

#[test]
fn arm_or_refuse_ignores_non_clear_text() {
    let mut cc: Option<ClearConfirm> = None;
    let mut chat = view("plan");
    let mut flash: Option<(String, u32)> = None;
    assert_eq!(
        arm_or_refuse(&mut cc, &mut chat, &mut flash, 3, false, "/plan", None),
        None
    );
    assert!(cc.is_none(), "non-clear text must not arm");
    assert!(flash.is_none(), "non-clear text raises no flash");
    assert!(chat.blocks.is_empty());
}

#[test]
fn fire_refusal_matches_gate() {
    assert_eq!(fire_refusal(false, "plan", 1), None, "idle plan may fire");
    let (text, tick) = fire_refusal(true, "plan", 2).expect("running refuses the fire");
    assert!(text.contains("运行中"), "flash: {text}");
    assert_eq!(tick, 2);
    let (text, _) = fire_refusal(false, "act", 3).expect("non-plan refuses the fire");
    assert!(text.contains("plan 模式空闲时"), "flash: {text}");
    // Running still wins over the mode check at fire time.
    let (text, _) = fire_refusal(true, "act", 4).expect("refused");
    assert!(text.contains("运行中"), "flash: {text}");
}

/// The fire-path wrapper keeps the merged command text reachable with ↑ and
/// returns the refusal flash; an admitted fire touches neither.
#[test]
fn refuse_fire_keeps_text_in_history_and_raises_flash() {
    let mut history: Vec<String> = Vec::new();
    let mut hist_idx = Some(0);
    let armed = arm(Some("finish it".into()), None);
    let (text, tick) = refuse_fire(&armed, false, &view("act"), &mut history, &mut hist_idx, 7)
        .expect("act mode refuses the fire");
    assert_eq!(history, vec!["/act_clear_context finish it".to_string()]);
    assert_eq!(hist_idx, None);
    assert!(text.contains("plan 模式空闲时"));
    assert_eq!(tick, 7);

    let mut history: Vec<String> = Vec::new();
    let bare = arm(None, None);
    assert!(refuse_fire(&bare, false, &view("plan"), &mut history, &mut None, 7).is_none());
    assert!(history.is_empty(), "an admitted fire leaves history alone");
}

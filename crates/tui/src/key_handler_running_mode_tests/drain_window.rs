//! Clear-context text in the "stage gap" states: the parent reports idle
//! while its subagent batch is still draining (`subagents_running > 0`), with
//! or without a focused child. Neither the key layer's running gate nor the
//! idle submit gate covers these on its own, so they are pinned here.

use super::*;

/// Drive `handle_key` with every busy/focus knob explicit.
#[allow(clippy::too_many_arguments)]
fn press(
    command: &str,
    code: KeyCode,
    running: bool,
    subagents_running: bool,
    subagent_focused: bool,
    agent: &str,
) -> (KeyAction, String, usize) {
    let mut input = command.to_string();
    let mut cursor = input.chars().count();
    let mut hist_idx = None;
    let mut scroll = 0;
    let mut follow = true;
    let mut last_esc = None;
    let mut skill_menu = None;
    let mut undo_state = crate::undo::init(&input, cursor);
    let mut queue_scroll = 0;
    let action = handle_key(
        KeyEvent::new(code, KeyModifiers::NONE),
        &crate::keymap::KeyBindings::from_config(&opencoder_core::Config::default()),
        &mut input,
        &mut cursor,
        &[],
        &mut hist_idx,
        running,
        subagents_running,
        agent,
        &mut scroll,
        &mut follow,
        &mut last_esc,
        &mut skill_menu,
        80,
        2,
        subagent_focused,
        false, // sidecar_focused
        false,
        &mut undo_state,
        &mut queue_scroll,
        &mut None,
        None,
    );
    (action, input, cursor)
}

const CLEAR_TEXTS: [&str; 3] = ["/act_clear_context", "/clear_context", "/clear_context now"];

/// Tab is the queue arm while live subagents drain (parent idle). A queued
/// clear-context item would be applied by the runner at its next consumption
/// point — skipping the plan-only gate AND the countdown guard — so it is
/// refused before the text is consumed, in every agent. Bare `/act`/`/plan`
/// keep their queue semantics.
#[test]
fn drain_window_tab_clear_context_blocked_in_every_agent() {
    for agent in ["act", "plan"] {
        for command in CLEAR_TEXTS {
            let (action, input, cursor) = press(command, KeyCode::Tab, false, true, false, agent);
            assert!(
                matches!(action, KeyAction::ModeSwitchBlocked),
                "{agent} {command}"
            );
            assert_eq!(
                input, command,
                "{agent} {command}: blocked clear keeps the input line"
            );
            assert_eq!(cursor, command.chars().count());
        }
        let (action, input, _) = press("/plan", KeyCode::Tab, false, true, false, agent);
        assert!(
            matches!(action, KeyAction::Queue(text) if text == "/plan"),
            "{agent}"
        );
        assert!(
            input.is_empty(),
            "bare mode switch still queues while subagents drain"
        );
    }
}

/// Enter in the drain window (no child focused) is still a plain submit in
/// every agent: the downstream `arm_or_refuse` owns the plan-only decision
/// (plan arms, act gets the mode flash).
#[test]
fn drain_window_enter_clear_context_still_submits_in_every_agent() {
    for agent in ["act", "plan"] {
        for command in CLEAR_TEXTS {
            let (action, input, _) = press(command, KeyCode::Enter, false, true, false, agent);
            assert!(
                matches!(action, KeyAction::Submit(text) if text == command),
                "{agent} {command}"
            );
            assert!(
                input.is_empty(),
                "{agent} {command}: submit consumes the input line"
            );
        }
    }
}

/// Enter while a subagent is focused — parent idle OR running — must never
/// hand clear-context text to the child: its runner applies control commands
/// to the CHILD session (the fold would hit the child's transcript). Blocked
/// before consumption, input preserved.
#[test]
fn focused_subagent_enter_clear_context_blocked_idle_and_running() {
    for agent in ["act", "plan"] {
        for running in [false, true] {
            for command in CLEAR_TEXTS {
                let (action, input, cursor) =
                    press(command, KeyCode::Enter, running, true, true, agent);
                assert!(
                    matches!(action, KeyAction::ModeSwitchBlocked),
                    "running={running} {agent} {command}"
                );
                assert_eq!(input, command, "running={running} {agent} {command}");
                assert_eq!(cursor, command.chars().count());
            }
        }
    }
    // Plain text to the focused child is untouched (steer semantics).
    let (action, _, _) = press("keep going", KeyCode::Enter, false, true, true, "act");
    assert!(matches!(action, KeyAction::SubagentSteer(text) if text == "keep going"));
}

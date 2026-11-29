//! Keyboard event handling — extracted from `app.rs` to keep file sizes
//! within the 800-line limit. Contains the `KeyAction` enum, the main
//! `handle_key` dispatcher, and the `move_hist` history-cycle helper.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::keymap::KeyBindings;

use opencoder_core::discover_skills;

use crate::composer;
use crate::menu::{handle_menu_key, MenuOutcome, SkillMenu};

/// Window for double-Esc hard-abort (milliseconds).
pub(crate) const ESC_CANCEL_WINDOW_MS: u64 = 350;

/// Decision returned by `handle_key` for the event loop to act on.
#[derive(Debug)]
pub(crate) enum KeyAction {
    None,
    Submit(String),
    Steer(String),
    /// Enter on a focused RUNNING subagent — steer the CHILD session, not the
    /// parent. The steer is admitted to the child session and pushed onto the
    /// child view's steer panel (see `subagent_input::admit_subagent_steer`);
    /// the parent's turn, skill tokens and steer panel are untouched.
    SubagentSteer(String),
    /// Ctrl+Enter inside a subtask child session: append the finished subtask's
    /// result to the parent (main) task and switch back. The payload is the
    /// CURRENT session id (the subtask child).
    AppendSubtask(String),
    Queue(String),
    /// Tab-queue attempted while a running subagent is focused. A queue
    /// normally targets the *parent* session, which would leak input into
    /// the parent agent — so it is rejected here. The input box is left
    /// untouched so the user can press Enter to steer the subagent instead.
    QueueUnsupported,
    /// A `/sidecar <question>` submission (or a follow-up typed inside the
    /// focused sidecar box). Routed to the sidecar actor — never through
    /// steer/queue/prompt — so the main task keeps running untouched.
    /// An empty question is the bare `/sidecar` form: enter a FRESH panel
    /// (destroy-on-entry: the previous conversation is reset and the empty
    /// panel shows its enter hint).
    SidecarAsk(String),
    /// A bare act/plan switch (`/act`, `/plan`) — or a clear-context text
    /// (`/act_clear_context…` / legacy `/clear_context…`, bare or compound),
    /// or Shift+Tab in plan mode — was entered while the parent turn runs:
    /// refused with the busy flash. A mode switch never applies mid-flight
    /// and is never queued, and the plan-only clear-context fold must not
    /// race the in-flight turn either. While a running subagent is focused
    /// every mode command is blocked too (subagents have no mode concept,
    /// so it can neither steer the child nor be deferred to a parent
    /// boundary). The input remains untouched so the user can retry at an
    /// idle boundary.
    ModeSwitchBlocked,
    SelectAgent(String),
    OpenTask,
    /// Ctrl+T: preserve the transcript and toggle the parent between act and
    /// plan. The dispatcher applies the switch when the parent is idle; while
    /// running it refuses with the busy flash (mode switches never land
    /// mid-flight).
    SwitchAgent(String),
    Cancel,
    /// Shift+Tab in plan mode: arm the clear-context countdown confirm instead
    /// of firing outright — the plan is preserved and handed to act. (Shift+Tab
    /// in act mode is the non-destructive way back: SwitchAgent("plan").)
    /// The guard keeps that boundary visible and lets Esc 回撤 before it lands.
    /// `rest` is the swallowed composer draft forwarded as the compound tail;
    /// `draft` is the same raw (untrimmed) text kept for the guard's Esc 回撤
    /// to put back into the composer verbatim.
    ArmClearConfirm {
        rest: Option<String>,
        draft: Option<String>,
    },
    /// Enter the plan-text editor (Shift+I in plan mode when idle).
    EnterPlanEdit,
    /// Activate a skill picked from the `$` menu, or clear the active skill
    /// (None) via the menu's dedicated clear row. app.rs routes both through
    /// `apply_skill_selection`, which persists set (skill=…) and clear
    /// (clear_skill) to the store.
    SetSkill(Option<(String, String)>),
    OpenKeymap,
    Clip,
    OpenCommand,
    /// Execute a local `!cmd` — run a non-interactive shell command.
    Bash(String),
    Quit,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_key(
    k: KeyEvent,
    bindings: &KeyBindings,
    input: &mut String,
    cursor_idx: &mut usize,
    history: &[String],
    hist_idx: &mut Option<usize>,
    running: bool,
    // Whether any subagents are live (`chat.subagents_running > 0`). The
    // parent turn may already report idle while its subagent batch is still
    // draining (cancel grace, reabsorb tail), so Tab's
    // queue-vs-submit arm must treat live subagents as busy too.
    subagents_running: bool,
    agent: &str,
    scroll: &mut u32,
    follow: &mut bool,
    last_esc: &mut Option<Instant>,
    skill_menu: &mut Option<SkillMenu>,
    inner_w: u16,
    prompt_w: u16,
    subagent_focused: bool,
    // Whether the sidecar interaction box is focused (`chat.sidecar_focus`).
    // Mutually exclusive with `subagent_focus`. While set, Enter always
    // routes to the sidecar actor and Tab can never queue into the parent.
    sidecar_focused: bool,
    input_disabled: bool,
    undo_state: &mut crate::undo::UndoState,
    queue_scroll: &mut u32,
    agent_menu: &mut Option<crate::agent_menu::AgentMenu>,
    // `Some(current_session_id)` only when the app descended into this
    // session FROM a parent task (subtask child). Arms Ctrl+Enter as the
    // return-to-parent action; `None` keeps Ctrl+Enter swallowed.
    subtask_child: Option<&str>,
) -> KeyAction {
    // Modal skill picker: intercept all keys while open.
    if skill_menu.is_some() {
        return match handle_menu_key(skill_menu, k) {
            MenuOutcome::Quit => KeyAction::Quit,
            // A skill pick inserts a `$name` token at the cursor (the `$`
            // that opened the menu was already consumed). The skill body is
            // resolved and loaded on submit, not here, so picking is cheap and
            // reversible (backspace removes the token).
            MenuOutcome::Pick((name, _body)) => {
                let token = format!("${} ", name);
                let (s, i) = composer::insert_str(input, *cursor_idx, &token);
                *input = s;
                *cursor_idx = i;
                crate::undo::snapshot(undo_state, input, *cursor_idx, false);
                KeyAction::None
            }
            // The dedicated clear row: deactivate the active skill instead
            // of picking one. Routed through the same `SetSkill(None)`
            // plumbing as a pick, so app.rs persists the clear.
            MenuOutcome::Clear => KeyAction::SetSkill(None),
            MenuOutcome::Idle => KeyAction::None,
        };
    }
    // Agent picker (`/agent`): intercept all keys while open, same slot
    // pattern as the pickers above. A pick REPLACES the composer with the
    // runner's `/agent <name> ` control head — the opener (command popup
    // Enter or a bare `/agent` submit) left `/agent` behind, and the pick
    // completes it with the chosen name so the normal submit path applies
    // the switch at the runner's control boundary.
    if agent_menu.is_some() {
        return match crate::agent_menu::handle_agent_key(agent_menu, k) {
            crate::agent_menu::AgentOutcome::Pick(name) => {
                input.clear();
                *cursor_idx = 0;
                crate::undo::reset(undo_state, input, *cursor_idx);
                KeyAction::SelectAgent(name)
            }
            crate::agent_menu::AgentOutcome::Quit => KeyAction::Quit,
            crate::agent_menu::AgentOutcome::Idle => KeyAction::None,
        };
    }
    // Queue/steer panel scroll keys: Shift+PageUp looks at older pending
    // entries (toward the top), Shift+PageDown moves toward newer ones
    // (toward the bottom). Plain PageUp/PageDown keep scrolling the body
    // (below). A stale offset is clamped on the next render, so these are
    // safe even while the panel is hidden.
    if k.modifiers.contains(KeyModifiers::SHIFT) {
        match k.code {
            KeyCode::PageUp => {
                *queue_scroll = queue_scroll.saturating_sub(1);
                return KeyAction::None;
            }
            KeyCode::PageDown => {
                *queue_scroll = queue_scroll.saturating_add(1);
                return KeyAction::None;
            }
            _ => {}
        }
    }
    // Body scroll keys (PageUp / PageDown) — shared between enabled
    // and disabled (subagent-focus) states so scrolling always works.
    if apply_scroll(&k, scroll, follow) {
        return KeyAction::None;
    }

    // Subagent-focus view: disable text input, submit, steer, queue. Only
    // scroll (handled above), mode-switch keys (below), and global keys
    // (Quit, Help) are honoured.
    if input_disabled {
        if bindings.quit.matches(&k) {
            return KeyAction::Quit;
        }
        if bindings.cancel.matches(&k) {
            // Idle: quit like Ctrl+D. Busy (running turn OR live subagents —
            // the parent may already report idle while its subagent batch
            // still drains): cancel the in-flight work.
            return if running || subagents_running {
                KeyAction::Cancel
            } else {
                KeyAction::Quit
            };
        }
        if bindings.help.matches(&k) {
            return KeyAction::OpenKeymap;
        }
        if bindings.switch_mode.matches(&k) {
            return KeyAction::SwitchAgent(next_primary_agent(agent).into());
        }
        return KeyAction::None;
    }

    // forward_word / backward_word (default: Alt+F / Alt+B).
    if bindings.forward_word.matches(&k) {
        *cursor_idx = composer::forward_word(input, *cursor_idx);
        return KeyAction::None;
    }
    if bindings.backward_word.matches(&k) {
        *cursor_idx = composer::backward_word(input, *cursor_idx);
        return KeyAction::None;
    }

    // --- Config-driven Ctrl bindings ---
    if bindings.quit.matches(&k) {
        return KeyAction::Quit;
    }
    if bindings.help.matches(&k) {
        return KeyAction::OpenKeymap;
    }
    if bindings.newline.matches(&k) {
        let (s, i) = composer::insert_newline(input, *cursor_idx);
        *input = s;
        *cursor_idx = i;
        crate::undo::snapshot(undo_state, input, *cursor_idx, false);
        return KeyAction::None;
    }
    if bindings.cursor_home.matches(&k) {
        *cursor_idx = 0;
        return KeyAction::None;
    }
    if bindings.cursor_end.matches(&k) {
        *cursor_idx = input.chars().count();
        return KeyAction::None;
    }
    if bindings.delete_word.matches(&k) {
        if let Some((s, i)) = composer::delete_word_back(input, *cursor_idx) {
            *input = s;
            *cursor_idx = i;
            crate::undo::snapshot(undo_state, input, *cursor_idx, false);
        }
        return KeyAction::None;
    }
    if bindings.clear_input.matches(&k) {
        if !input.is_empty() {
            input.clear();
            *cursor_idx = 0;
            crate::undo::snapshot(undo_state, input, *cursor_idx, false);
        }
        return KeyAction::None;
    }
    if bindings.switch_mode.matches(&k) {
        return KeyAction::SwitchAgent(next_primary_agent(agent).into());
    }
    if bindings.paste_image.matches(&k) {
        return KeyAction::Clip;
    }
    if bindings.cancel.matches(&k) {
        // Idle: quit like Ctrl+D. Busy (running turn OR live subagents —
        // the drain window reports the parent idle while work continues):
        // cancel instead of quitting the app mid-flight.
        return if running || subagents_running {
            KeyAction::Cancel
        } else {
            KeyAction::Quit
        };
    }
    if bindings.undo.matches(&k) {
        if let Some((s, i)) = crate::undo::undo(undo_state, input, *cursor_idx) {
            *input = s;
            *cursor_idx = i;
        }
        return KeyAction::None;
    }
    if bindings.redo.matches(&k) {
        if let Some((s, i)) = crate::undo::redo(undo_state, input, *cursor_idx) {
            *input = s;
            *cursor_idx = i;
        }
        return KeyAction::None;
    }
    // Ctrl+Enter: return from a subtask child session to its parent task,
    // appending the subtask's question/result/tokens there. Armed only when
    // the TUI entered this session from a parent (main_task_id); every other
    // Ctrl+Enter remains swallowed (previous behavior).
    if let Some(id) = subtask_child {
        if k.code == KeyCode::Enter && k.modifiers.contains(KeyModifiers::CONTROL) {
            return KeyAction::AppendSubtask(id.to_string());
        }
    }
    // Swallow any remaining Ctrl+key that didn't match a binding.
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        return KeyAction::None;
    }
    match k.code {
        KeyCode::Enter => {
            // Shift+Enter / Alt+Enter insert a newline (multi-line input).
            if k.modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
            {
                let (s, i) = composer::insert_newline(input, *cursor_idx);
                *input = s;
                *cursor_idx = i;
                crate::undo::snapshot(undo_state, input, *cursor_idx, false);
                return KeyAction::None;
            }
            if input.trim().is_empty() {
                return KeyAction::None;
            }
            let text = input.trim().to_string();
            if (agent.starts_with("agent:") || agent.starts_with("operator:")) && text == "/stop" {
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                return KeyAction::Cancel;
            }
            if matches!(
                crate::command::parse(&text),
                Some(crate::command::SlashAction::Task)
            ) {
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                return KeyAction::OpenTask;
            }
            if is_agent_command(&text) {
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                return KeyAction::SelectAgent(
                    text.strip_prefix("/agent").unwrap_or("").trim().to_owned(),
                );
            }
            // A bare act/plan switch while the parent turn runs is refused:
            // a mid-flight switch would re-aim the session the worker is
            // streaming into. Compound forms (`/plan review …`) are task
            // submissions and steer as before — except the clear-context
            // fold (either spelling, bare or compound): it is plan-only and
            // must never race the in-flight turn, so it is refused here
            // BEFORE the text is consumed, keeping the draft for an idle
            // retry. It is also refused while a subagent is focused even on
            // an idle parent: the steer would reach the child's runner, which
            // applies the command to the CHILD session. While a running
            // subagent is focused every mode command stays blocked (subagents
            // have no mode concept — it would otherwise steer the child as
            // plain text). Either way the typed text stays for an idle retry.
            if (running && is_bare_mode_switch(&text))
                || ((running || subagent_focused) && crate::clear_confirm::is_clear_context(&text))
                || (running
                    && subagent_focused
                    && opencoder_session::control_cmd::is_mode_control(&text))
            {
                return KeyAction::ModeSwitchBlocked;
            }
            // Sidecar focus: Enter is a follow-up question to the sidecar
            // conversation — the parent's steer/submit paths are unreachable
            // while the sidecar box is focused. Bare `/sidecar` (empty
            // question) still lands here; the app arm enters a FRESH panel
            // (destroy-on-entry — the old conversation is reset, the empty
            // panel shows its enter hint). The full `/sidecar <question>`
            // form typed inside the box is normalized too: the prefix must
            // never be echoed to the model.
            if sidecar_focused {
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                let question = opencoder_session::parse_sidecar_question(&text).unwrap_or(text);
                return KeyAction::SidecarAsk(question);
            }
            // `/sidecar <question>` intercepts in BOTH states — idle and
            // running. That is the whole point: the question goes to the
            // sidecar actor directly, so the main task keeps running without
            // being steered, queued or interrupted.
            if let Some(question) = opencoder_session::parse_sidecar_question(&text) {
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                return KeyAction::SidecarAsk(question);
            }
            input.clear();
            *cursor_idx = 0;
            *hist_idx = None;
            crate::undo::reset(undo_state, input, *cursor_idx);
            // `!cmd` prefix → local non-interactive command execution.
            if let Some(cmd) = text.strip_prefix('!') {
                let cmd = cmd.trim();
                if !cmd.is_empty() {
                    return KeyAction::Bash(cmd.to_string());
                }
                return KeyAction::None;
            }
            // Enter = steer the focused CHILD session when a running subagent
            // is focused; steer the parent when it is running; Submit when idle.
            if subagent_focused {
                KeyAction::SubagentSteer(text)
            } else if running {
                KeyAction::Steer(text)
            } else {
                KeyAction::Submit(text)
            }
        }
        // Shift+Tab spelled as (Tab, SHIFT): several terminals report the
        // chord this way instead of BackTab. Same chord, same mode-aware action — the
        // plain queue/submit Tab arm below must not swallow it (on those
        // terminals it would submit the draft instead of arming/switching).
        // CONTROL/ALT/SUPER variants fall through to the plain Tab arm, same
        // as pre-regression behavior.
        KeyCode::Tab
            if k.modifiers.contains(KeyModifiers::SHIFT)
                && !k.modifiers.intersects(
                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                ) =>
        {
            shift_tab_action(
                agent,
                running,
                input,
                cursor_idx,
                hist_idx,
                subagent_focused,
                sidecar_focused,
                undo_state,
            )
        }
        KeyCode::Tab => {
            // Tab = follow-up (queue) when busy (running turn OR live
            // subagents); normal submit only when fully idle.
            if input.trim().is_empty() {
                return KeyAction::None;
            }
            let text = input.trim().to_string();
            if (agent.starts_with("agent:") || agent.starts_with("operator:")) && text == "/stop" {
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                return KeyAction::Cancel;
            }
            if matches!(
                crate::command::parse(&text),
                Some(crate::command::SlashAction::Task)
            ) {
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                return KeyAction::OpenTask;
            }
            if is_agent_command(&text) {
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                return KeyAction::SelectAgent(
                    text.strip_prefix("/agent").unwrap_or("").trim().to_owned(),
                );
            }
            // Focused running subagent: a queue would be admitted to the parent
            // session and affect the parent agent — reject it (mode commands
            // included) instead, leaving the typed text so Enter can submit it
            // as a subagent steer.
            // Sidecar focus likewise: the queue targets the parent, which a
            // sidecar follow-up must never leak into — Enter asks the sidecar.
            if subagent_focused || sidecar_focused {
                return KeyAction::QueueUnsupported;
            }
            // A bare act/plan switch never queues mid-flight: it would land
            // at the next idle boundary unannounced. Clear-context text
            // (either spelling, bare or compound) is refused whenever Tab
            // is the queue arm — parent running OR live subagents: a queued
            // item is applied by the runner at the next consumption point,
            // skipping both the plan-only gate and the countdown guard. A
            // focused subagent already returns `QueueUnsupported` above.
            // Refuse and keep the typed text (Enter on the same input shows
            // the same flash).
            if (running && is_bare_mode_switch(&text))
                || ((running || subagents_running) && crate::clear_confirm::is_clear_context(&text))
            {
                return KeyAction::ModeSwitchBlocked;
            }
            input.clear();
            *cursor_idx = 0;
            *hist_idx = None;
            crate::undo::reset(undo_state, input, *cursor_idx);
            if running || subagents_running {
                KeyAction::Queue(text)
            } else {
                KeyAction::Submit(text)
            }
        }
        // CONTROL/ALT/SUPER chord variants are filtered off: the retired
        // ctrl+shift+tab is reported by many terminals as BackTab+CONTROL|SHIFT
        // and must stay inert — never arm the guard, never switch modes. This
        // mirrors the confirm side (`clear_confirm::intercept`): a chord that
        // cannot confirm the guard must not be able to arm it either.
        KeyCode::BackTab
            if !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) =>
        {
            shift_tab_action(
                agent,
                running,
                input,
                cursor_idx,
                hist_idx,
                subagent_focused,
                sidecar_focused,
                undo_state,
            )
        }
        KeyCode::Esc => {
            // Double-Esc within the window while busy => hard-abort. Busy is
            // `running || subagents_running`: during the subagent drain
            // window (cancel grace, reabsorb tail) the
            // parent already reports idle — gating on `running` alone made
            // the abort a silent no-op exactly when the user wanted to stop.
            let now = Instant::now();
            let is_double = (running || subagents_running)
                && last_esc
                    .map(|t| now.duration_since(t) < Duration::from_millis(ESC_CANCEL_WINDOW_MS))
                    .unwrap_or(false);
            if is_double {
                *last_esc = None;
                KeyAction::Cancel
            } else {
                *last_esc = Some(now);
                input.clear();
                *cursor_idx = 0;
                *hist_idx = None;
                crate::undo::reset(undo_state, input, *cursor_idx);
                KeyAction::None
            }
        }
        KeyCode::Up => {
            let (row, _) = composer::cursor_row_col(input, *cursor_idx, inner_w, prompt_w);
            if row > 0 {
                *cursor_idx =
                    composer::move_cursor_vertical(input, *cursor_idx, -1, inner_w, prompt_w);
            } else {
                move_hist(history, hist_idx, input, cursor_idx, -1);
                crate::undo::reset(undo_state, input, *cursor_idx);
            }
            KeyAction::None
        }
        KeyCode::Down => {
            let total = composer::display_rows(input, inner_w, prompt_w) as usize;
            let (row, _) = composer::cursor_row_col(input, *cursor_idx, inner_w, prompt_w);
            if row + 1 < total {
                *cursor_idx =
                    composer::move_cursor_vertical(input, *cursor_idx, 1, inner_w, prompt_w);
            } else {
                move_hist(history, hist_idx, input, cursor_idx, 1);
                crate::undo::reset(undo_state, input, *cursor_idx);
            }
            KeyAction::None
        }
        KeyCode::Left => {
            *cursor_idx = cursor_idx.saturating_sub(1);
            KeyAction::None
        }
        KeyCode::Right => {
            *cursor_idx = (*cursor_idx + 1).min(input.chars().count());
            KeyAction::None
        }
        KeyCode::Backspace => {
            if let Some((s, i)) = composer::backspace(input, *cursor_idx) {
                *input = s;
                *cursor_idx = i;
                crate::undo::snapshot(undo_state, input, *cursor_idx, false);
            }
            KeyAction::None
        }
        KeyCode::Char(c) => {
            // Alt+Char: tmux escape-time merges Esc into Alt+char, so unhandled
            // Alt combos must never reach the input box (ghost garbage guard).
            // Explicit Alt bindings (f/F/b/B/Tab) are handled above; Alt+Ctrl
            // combos keep their raw semantics.
            if k.modifiers.contains(KeyModifiers::ALT)
                && !k.modifiers.contains(KeyModifiers::CONTROL)
            {
                return KeyAction::None;
            }
            // Shift+I (uppercase I) enters plan-text edit — ONLY in the
            // plan (read-only) agent, idle, and the input box is empty.
            // Once the user starts typing, regular `I` insertion resumes.
            if c == 'I' && agent == "plan" && !running && !input_disabled && input.is_empty() {
                return KeyAction::EnterPlanEdit;
            }
            if c == '$' && !agent.starts_with("agent:") && !agent.starts_with("operator:") {
                *skill_menu = Some(SkillMenu::new(discover_skills()));
                return KeyAction::None;
            }
            // `/` on empty input opens the slash-command picker. Bare `/` +
            // Enter defaults to /task (first row) for muscle memory.
            if c == '/' && input.is_empty() && *cursor_idx == 0 {
                return KeyAction::OpenCommand;
            }
            let (s, i) = composer::insert_char(input, *cursor_idx, c);
            *input = s;
            *cursor_idx = i;
            crate::undo::snapshot(undo_state, input, *cursor_idx, true);
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

fn is_agent_command(text: &str) -> bool {
    ["/agent"].iter().any(|head| {
        text == *head
            || text
                .strip_prefix(head)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    })
}

/// Shared Shift+Tab action — both spellings (`BackTab`, and `(Tab, SHIFT)`
/// as reported by some terminals) route here. Mode-aware: in any non-plan
/// agent (act, or a custom agent) it switches to the read-only plan agent
/// — a non-destructive switch (context preserved), so no countdown guard
/// is needed; the busy gate in the dispatcher still defers it to an idle
/// boundary. Only in plan mode does it arm the clear-context countdown
/// (see `ArmClearConfirm`): keep the plan, fold into act and execute — gated
/// like the typed command (`clear_confirm::gate`): while the parent turn
/// runs the chord is refused with `ModeSwitchBlocked` (the fold must never
/// race the in-flight turn; the draft stays in the composer untouched).
/// The arm is also a PARENT-session operation: while a running subagent or
/// the sidecar box is focused it must not arm — the armed guard would
/// swallow the next Enter (merging the steer / sidecar-ask text meant for
/// the focused pane into the compound clear command), so the chord is inert
/// there, mirroring the plain Tab arm's QueueUnsupported gate.
#[allow(clippy::too_many_arguments)]
fn shift_tab_action(
    agent: &str,
    running: bool,
    input: &mut String,
    cursor_idx: &mut usize,
    hist_idx: &mut Option<usize>,
    subagent_focused: bool,
    sidecar_focused: bool,
    undo_state: &mut crate::undo::UndoState,
) -> KeyAction {
    // The fold is plan-only: every other agent takes the plain switch to
    // plan (custom agents included) instead of arming.
    if agent != "plan" {
        return KeyAction::SwitchAgent("plan".into());
    }
    if subagent_focused || sidecar_focused {
        return KeyAction::None;
    }
    // Plan mode + a turn in flight: refuse like the typed command — the
    // draft is not consumed, so the user can retry at an idle boundary.
    if running {
        return KeyAction::ModeSwitchBlocked;
    }
    // Arm the clear-context countdown. The draft is forwarded as the
    // compound rest; it is cleared from the composer now. The raw text
    // rides along as `draft` so the guard's Esc (回撤) puts it back
    // verbatim — arming must lose nothing.
    let draft = (!input.is_empty()).then(|| input.clone());
    let rest = input.trim().to_string();
    let rest = (!rest.is_empty()).then_some(rest);
    input.clear();
    *cursor_idx = 0;
    *hist_idx = None;
    crate::undo::reset(undo_state, input, *cursor_idx);
    KeyAction::ArmClearConfirm { rest, draft }
}

fn next_primary_agent(agent: &str) -> &'static str {
    if agent == "plan" {
        "act"
    } else {
        "plan"
    }
}

/// A BARE act/plan switch input (`/act`, `/plan`): a control command whose
/// target is the primary agent and that carries no trailing task text.
/// Compound forms (`/plan review this`) are task submissions — the mode
/// switch rides along at the idle boundary and is never gated here.
pub(crate) fn is_bare_mode_switch(text: &str) -> bool {
    matches!(
        opencoder_session::control_cmd::split_control_prefix(text),
        Some((opencoder_session::control_cmd::ControlCmd::SwitchAgent(_), rest))
            if rest.as_deref().is_none_or(|r| r.trim().is_empty())
    )
}

/// Handle body-scroll keys uniformly.
pub(crate) fn apply_scroll(k: &KeyEvent, scroll: &mut u32, follow: &mut bool) -> bool {
    match k.code {
        KeyCode::PageUp => {
            *scroll = scroll.saturating_sub(20);
            *follow = false;
            true
        }
        KeyCode::PageDown => {
            *follow = true;
            true
        }
        _ => false,
    }
}

fn move_hist(
    history: &[String],
    hist_idx: &mut Option<usize>,
    input: &mut String,
    cursor_idx: &mut usize,
    delta: i32,
) {
    if history.is_empty() {
        return;
    }
    // If not currently browsing history, Down is a no-op (don't wipe input).
    if delta > 0 && hist_idx.is_none() {
        return;
    }
    let cur = hist_idx.unwrap_or(history.len());
    let next = (cur as i32 + delta).clamp(0, history.len() as i32) as usize;
    if next < history.len() {
        *hist_idx = Some(next);
        *input = history[next].clone();
    } else {
        *hist_idx = None;
        input.clear();
    }
    *cursor_idx = input.chars().count();
}

#[cfg(test)]
#[path = "key_handler_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "key_handler_plan_edit_tests.rs"]
mod plan_edit_tests;

#[cfg(test)]
#[path = "key_handler_queue_scroll_tests.rs"]
mod queue_scroll_tests;

#[cfg(test)]
#[path = "key_handler_file_mention_tests.rs"]
mod file_mention_tests;

#[cfg(test)]
#[path = "key_handler_sidecar_tests.rs"]
mod sidecar_tests;

#[cfg(test)]
#[path = "key_handler_running_mode_tests.rs"]
mod running_mode_tests;

#[cfg(test)]
#[path = "key_handler_cancel_busy_tests.rs"]
mod cancel_busy_tests;

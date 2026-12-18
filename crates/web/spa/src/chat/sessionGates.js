// sessionGates.js — session-level admission gates for the chat console,
// ported from the TUI contracts the web panel must mirror:
//   crates/session/src/control_cmd.rs  → splitControlPrefix (control heads,
//       `/agent <name>` included), consumedEchoText already lives in reduce.js;
//   crates/tui/src/key_handler.rs      → isBareModeSwitch + the running-path
//       block (a bare act/plan switch mid-flight is refused, never queued);
//   crates/tui/src/clear_confirm.rs    → headRest / mergeTyped / commandText /
//       remainingSecs / isExpired / banner / gate (+ refusal texts);
//   crates/tui/src/worker.rs           → switchGate (busy = parent turn in
//       flight OR a live subagent) and the /compact busy refusal.
// Pure functions only — no React, no fetch. vitest exercises them directly
// (sessionGates.test.js) and the DOM suites pin the wiring.

/// Canonical clear-context command (`/clear_context` stays a legacy alias,
/// persisted inputs may still carry it). Same constant as
/// clear_confirm.rs::CLEAR_CONTEXT_CMD.
export const CLEAR_CONTEXT_CMD = '/act_clear_context';

/// Countdown window before an armed clear-context fires on its own
/// (clear_confirm.rs::CLEAR_CONFIRM_WINDOW_MS).
export const CLEAR_CONFIRM_WINDOW_MS = 5000;

/// Shared busy flash for a refused bare mode switch
/// (app_helpers.rs::mode_switch_busy_flash).
export const MODE_BUSY_FLASH = '⚠ 任务运行中不可切换状态';

/// Fixed refusal for a non-plan session (clear_confirm.rs::CLEAR_MODE_FLASH):
/// the fold-and-restart is a plan-mode affordance only.
export const CLEAR_MODE_FLASH = '⚠ 清空上下文仅 plan 模式空闲时可用';

/// /compact while a drain runs is refused outright — the runner owns the
/// compaction boundary and a concurrent POST would restart the transcript.
export const COMPACT_BUSY_FLASH = '[compact] busy — retry when idle';

/// TUI config_menu_busy_flash parity: /env switch is refused while a turn runs.
export const ENV_BUSY_FLASH = '⚠ 任务运行中不可切换配置 Env，请在任务结束后重试';

/// Trimmed tail after `consumed` — `null` when nothing follows (a BARE
/// command). Mirrors control_cmd.rs: the tail may only be empty or
/// whitespace-led.
const tailAfter = (trimmed, consumed) => {
  const after = trimmed.slice(consumed.length).trim();
  return after || null;
};

/// Split a compound prompt into its leading control command and any trailing
/// argument. Port of control_cmd.rs::split_control_prefix:
///   `/act` `/plan`            → { cmd: 'switch', name, rest }
///   `/agent <name> [args]`    → { cmd: 'switch', name, rest } (args after the
///                               name token; the name is part of the command)
///   bare `/agent`             → { cmd: 'agentlist', name: null, rest: null }
///   `/act_clear_context` and legacy `/clear_context` → { cmd: 'clear', rest }
/// Returns null for anything else (plain prompt). The rest is `null` when the
/// command was bare.
export function splitControlPrefix(text) {
  const trimmed = String(text || '').trim();
  if (!trimmed) return null;
  const parts = trimmed.split(/\s+/);
  const head = parts[0];
  if (head === '/act' || head === '/plan') {
    return { cmd: 'switch', name: head.slice(1), rest: tailAfter(trimmed, head) };
  }
  if (head === '/act_clear_context' || head === '/clear_context') {
    return { cmd: 'clear', rest: tailAfter(trimmed, head) };
  }
  if (head === '/agent') {
    const name = parts[1];
    if (!name) return { cmd: 'agentlist', name: null, rest: null };
    const after = trimmed.slice(head.length).trim();
    return { cmd: 'switch', name, rest: tailAfter(after, name) };
  }
  return null;
}

/// A BARE act/plan switch input (`/act`, `/plan` — and `/agent <name>`, which
/// the 2026-12-02 changelog folds into the same bare-switch contract): a
/// control command whose target is an agent and that carries no trailing task
/// text. Compound forms (`/plan review this`) are task submissions and never
/// gate here (key_handler.rs::is_bare_mode_switch).
export function isBareModeSwitch(text) {
  const parsed = splitControlPrefix(text);
  return !!parsed && parsed.cmd === 'switch' && !parsed.rest;
}

/// Split a leading `/act_clear_context` (or legacy `/clear_context`) head off
/// `text`, returning `{ rest: string | null }` — `null` (the function result)
/// when the head is NOT the command. The head must be a complete token:
/// `/act_clear_contextx` is NOT the command (clear_confirm.rs::head_rest).
export function headRest(text) {
  const t = String(text || '').trim();
  let raw = null;
  if (t.startsWith(CLEAR_CONTEXT_CMD)) raw = t.slice(CLEAR_CONTEXT_CMD.length);
  else if (t.startsWith('/clear_context')) raw = t.slice('/clear_context'.length);
  if (raw === null) return null;
  if (raw && !/^\s/.test(raw)) return null;
  const rest = raw.trim();
  return { rest: rest || null };
}

/// True when `text` heads with the clear-context command (either spelling,
/// compound tail included) — the pre-consume gate (clear_confirm.rs).
export function isClearContext(text) {
  return headRest(text) !== null;
}

/// Full control-command text submitted when the countdown fires
/// (clear_confirm.rs::command_text).
export function commandText(rest) {
  return rest ? `${CLEAR_CONTEXT_CMD} ${rest}` : CLEAR_CONTEXT_CMD;
}

/// Fold the composer text typed during the countdown into the compound rest
/// (pure port of clear_confirm.rs::merge_typed): blank input leaves the arm
/// untouched; a re-typed clear-context command supersedes (its tail wins);
/// any other text appends to the armed rest (or becomes it).
export function mergeTyped(rest, typed) {
  const t = String(typed || '').trim();
  if (!t) return rest || null;
  const retype = headRest(t);
  if (retype) return retype.rest;
  const armed = rest || null;
  return armed ? `${armed} ${t}` : t;
}

/// Whole seconds left before the armed clear fires on its own
/// (clear_confirm.rs::remaining_secs — ceil, clamped at zero).
export function remainingSecs(armedAt, now, windowMs = CLEAR_CONFIRM_WINDOW_MS) {
  const elapsed = Math.max(0, now - armedAt);
  return Math.max(0, Math.ceil((windowMs - elapsed) / 1000));
}

/// True when the countdown window elapsed (clear_confirm.rs::expired).
export function isExpired(armedAt, now, windowMs = CLEAR_CONFIRM_WINDOW_MS) {
  return now - armedAt >= windowMs;
}

/// Countdown banner text (clear_confirm.rs::banner, spinner dropped — the
/// web renders the remaining seconds through ClearConfirmBar).
export function clearBannerText(secs) {
  return `[clear] ${secs}s 之后仅保留计划并执行…`;
}

/// Admission gate for the clear-context fold (clear_confirm.rs::gate): only
/// an idle plan-mode session may arm. `busy` takes precedence over the mode.
export function clearGate({ busy, agent }) {
  if (busy) return 'refuse-running';
  return agent === 'plan' ? 'arm' : 'refuse-mode';
}

/// Flash for a refused gate (clear_confirm.rs::refusal_flash — `arm` falls
/// back to the mode text; callers only raise on a refusal).
export function clearRefusalText(gate) {
  return gate === 'refuse-running' ? MODE_BUSY_FLASH : CLEAR_MODE_FLASH;
}

/// Direct-switch gate (worker.rs::gate_switch): a parent turn in flight OR
/// any live subagent OR any live /bg shell refuses the DIRECT switch — never
/// queued, the user retries when idle.
export function switchGate({ busy, liveSubagents = 0, liveBg = 0 }) {
  return busy || liveSubagents > 0 || liveBg > 0 ? 'skip' : 'run';
}

/// /compact admission: a drain or live background item in flight refuses.
export function compactGate(busy, liveBackground = 0) {
  return busy || liveBackground > 0 ? 'skip' : 'run';
}

/// /env switch admission: a drain or live background item in flight refuses.
export function envSwitchGate(busy, liveBackground = 0) {
  return busy || liveBackground > 0 ? 'skip' : 'run';
}

/// Live subagent 🤖 blocks still running — the web's `subagents_running`.
export function liveSubagentCount(turns) {
  return (Array.isArray(turns) ? turns : [])
    .filter((t) => t && t.kind === 'subagent' && t.status === 'running').length;
}

/// Live /bg shell blocks still running — the web's `bg_shells_running`.
export function liveBgCount(turns) {
  return (Array.isArray(turns) ? turns : [])
    .filter((t) => t && t.kind === 'bg_shell' && t.status === 'running').length;
}

/// Enter decision for the composer submission (key_handler.rs running path +
/// clear_confirm arm gate, folded into one pure table):
///   'block'        bare mode switch while busy — refused, draft preserved;
///   'clear-arm'    idle plan session + clear-context text — arm the countdown;
///   'clear-refuse' idle non-plan session + clear-context text — refused;
///   'steer'        busy with any other text (or clear-context text: the
///                  runner applies the fold at its consumption point) —
///                  verbatim POST, delivery decided by the caller;
///   'submit'       idle prompt — fresh dispatch.
export function enterDecision({ text, busy, agent }) {
  if (isClearContext(text)) {
    if (busy) return 'steer';
    return agent === 'plan' ? 'clear-arm' : 'clear-refuse';
  }
  if (busy && isBareModeSwitch(text)) return 'block';
  return busy ? 'steer' : 'submit';
}

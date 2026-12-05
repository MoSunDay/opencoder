// subagentCancel.js — two-click confirm for the `[✕ cancel]` link on a
// running 🤖 block (TUI subagent_cancel.rs parity, crates/tui/src). The first
// click ARMS the link (its label flips to `[✕ again?]`); a second click on the
// SAME subagent inside CANCEL_ARM_MS fires the hard-cancel POST. Any other
// click (another subagent, or the same one after the window) re-arms instead
// of firing, so a stray click can never stop a child. The arm is pure,
// transient view state — never persisted, never a transcript marker.
// Pure function module: no state, no side effects, the clock is injected (a
// ms number), no Date.now() in here, no class.

/// Lifetime of the armed state in milliseconds — the same 1.5 s the TUI's
/// "click again" status flash lives (MODE_FLASH_TICKS × ANIM_TICK_MS).
export const CANCEL_ARM_MS = 1500;

/// Route a click on `callId`'s cancel link. Fires only when the current arm
/// names that subagent AND is still inside the window (the arm is cleared
/// then); otherwise (re)arms on that subagent and reports `fire: false`.
///   nextCancelClick(arm, callId, now) → { arm, fire }
/// `arm` is null or `{ callId, armedAt }`; `now` is the click time in ms.
export function nextCancelClick(arm, callId, now) {
  if (arm && arm.callId === callId && now - arm.armedAt <= CANCEL_ARM_MS) {
    return { arm: null, fire: true };
  }
  return { arm: { callId, armedAt: now }, fire: false };
}

/// Milliseconds the arm set at `armedAt` still has left at `now` (0 once the
/// window lapsed) — what the label's lapse timer waits before clearing the
/// `[✕ again?]` prompt, so an arm never outlives its own window on screen.
export function armTimeLeft(arm, now) {
  return arm ? Math.max(0, CANCEL_ARM_MS - (now - arm.armedAt)) : 0;
}

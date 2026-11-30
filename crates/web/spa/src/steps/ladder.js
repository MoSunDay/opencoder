// steps/ladder.js — PURE ladder-lifecycle gates shared by stepsBlock.jsx
// (rendering), bubbleItems.js (bubble filtering) and their node tests. No
// React here on purpose: the same predicates drive the live region, the
// folded `N Steps` row and the bubble list.
//
// TUI parity (crates/tui/src):
//   * chat_steps.rs::settled_steps — while the sub-turn runs (no Say yet,
//     progress armed) the LAST step is IN FLIGHT: it streams only in the
//     turn live region and enters the ladder once it settles, so the folded
//     row counts `steps[..len-1]` (ZERO rows when the first step runs).
//   * chat_flatten.rs — the moment the follower Say starts streaming the
//     WHOLE ladder retires (the transcript shows only the Say) and returns
//     on seal as `N Steps: preview`.
//   * chat_live_turn.rs — the live region clears when Say begins.
// All functions are total: null / malformed turns degrade to "not running".

/// The turn's Say: a non-blank text part (image markers are presentation,
/// never Say text — they never close a turn).
export function turnHasSay(turn) {
  const say = turn && Array.isArray(turn.say) ? turn.say : [];
  return say.some((part) => (
    part && part.kind === 'text' && !part.image
      && typeof part.text === 'string' && part.text.trim().length > 0
  ));
}

/// The ladder is still running its own activity: before the Say, the
/// reducer's `progressActive` flag (older hand-built turns fall back to the
/// open-call test); after the Say, `sayActive` (the sayStreaming ladder flag).
export function ladderTurnRunning(turn) {
  if (!turn) {
    return false;
  }
  if (turnHasSay(turn)) {
    return turn.sayActive === true;
  }
  if (typeof turn.progressActive === 'boolean') {
    return turn.progressActive;
  }
  const steps = Array.isArray(turn.steps) ? turn.steps : [];
  return steps
    .flatMap((step) => ((step && Array.isArray(step.calls)) ? step.calls : []))
    .some((call) => call && call.output === null);
}

/// Rows the ladder itself renders while the sub-turn runs, or null when the
/// ladder is NOT in its running phase (render every row): the settled
/// prefix `steps[..len-1]`; an EMPTY array means the ladder renders zero
/// rows — the first in-flight step (the region is the only surface) or a
/// Say streaming below it (whole ladder retired, chat_flatten.rs).
export function settledSteps(turn, sayStreaming) {
  // Raw reducer turns (`kind: 'steps'`) and the grouped bubble turn
  // (`kind: 'assistant_turn'`, bubbleItems.js) carry the same ladder fields.
  if (!turn || (turn.kind !== 'steps' && turn.kind !== 'assistant_turn')
    || turnHasSay(turn) || !ladderTurnRunning(turn)) {
    return null;
  }
  if (sayStreaming === true) {
    return [];
  }
  const steps = Array.isArray(turn.steps) ? turn.steps : [];
  return steps.slice(0, -1);
}

/// True while the ladder renders nothing at all (see settledSteps).
export function ladderHidden(turn, sayStreaming) {
  const settled = settledSteps(turn, sayStreaming);
  return settled !== null && settled.length === 0;
}

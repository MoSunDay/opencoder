// steps/ladder.test.js — pure gates (no DOM) behind the ladder lifecycle,
// TUI parity: chat_steps.rs::settled_steps (the in-flight LAST step stays
// out of the ladder while progress is armed; zero rows when it is the only
// one) and chat_flatten.rs (the whole ladder retires while the follower Say
// streams). Consumed by StepsContent, TurnLiveRegion and itemsFromTurns.
import { describe, expect, it } from 'vitest';
import { ladderHidden, ladderTurnRunning, settledSteps, turnHasSay } from './ladder.js';

const call = (output) => ({ kind: 'tool', name: 'bash', output });
const step = (calls) => ({ thinking: 't', calls });
const say = (text) => ({ kind: 'text', role: 'assistant', text });

describe('turnHasSay', () => {
  it('counts only non-blank text parts; image markers never close a turn', () => {
    expect(turnHasSay({ kind: 'steps', say: [] })).toBe(false);
    expect(turnHasSay({ kind: 'steps', say: [say('  ')] })).toBe(false);
    expect(turnHasSay({ kind: 'steps', say: [{ kind: 'text', role: 'assistant', text: '[image]', image: true }] })).toBe(false);
    expect(turnHasSay({ kind: 'steps', say: [{ kind: 'text', role: 'assistant', text: 'x', image: true }] })).toBe(false);
    expect(turnHasSay({ kind: 'steps', say: [{ kind: 'think', text: 'y' }] })).toBe(false);
    expect(turnHasSay({ kind: 'steps', say: [say('done')] })).toBe(true);
    expect(turnHasSay(null)).toBe(false);
  });
});

describe('ladderTurnRunning', () => {
  it('before the Say: the progressActive flag, falling back to the open-call test', () => {
    expect(ladderTurnRunning({ kind: 'steps', progressActive: true, steps: [step([])] })).toBe(true);
    expect(ladderTurnRunning({ kind: 'steps', progressActive: false, steps: [step([call(null)])] })).toBe(false);
    // Older hand-built turns without the flag.
    expect(ladderTurnRunning({ kind: 'steps', steps: [step([call(null)])] })).toBe(true);
    expect(ladderTurnRunning({ kind: 'steps', steps: [step([call('ok')])] })).toBe(false);
    expect(ladderTurnRunning({ kind: 'steps', steps: [] })).toBe(false);
  });

  it('after the Say: sayActive owns the running hint, progressActive is ignored', () => {
    const withSay = { kind: 'steps', say: [say('done')], progressActive: true, steps: [step([call(null)])] };
    expect(ladderTurnRunning(withSay)).toBe(false);
    expect(ladderTurnRunning({ ...withSay, sayActive: true })).toBe(true);
  });

  it('is total on null / malformed turns', () => {
    expect(ladderTurnRunning(null)).toBe(false);
    expect(ladderTurnRunning({})).toBe(false);
    expect(ladderTurnRunning({ kind: 'steps', steps: [null, { calls: 'nope' }, { calls: [null] }] })).toBe(false);
  });
});

describe('settledSteps / ladderHidden', () => {
  const running = (steps) => ({ kind: 'steps', role: 'assistant', progressActive: true, steps });

  it('null (render every row) when the ladder is not running or already has its Say', () => {
    const steps = [step([]), step([])];
    expect(settledSteps({ kind: 'steps', progressActive: false, steps }, false)).toBeNull();
    expect(settledSteps({ kind: 'steps', steps: [step([call('ok')])] }, false)).toBeNull();
    expect(settledSteps({ ...running(steps), say: [say('x')] }, false)).toBeNull();
    expect(settledSteps(null, false)).toBeNull();
    expect(settledSteps({ kind: 'text', role: 'assistant', progressActive: true }, false)).toBeNull();
    expect(ladderHidden({ kind: 'steps', progressActive: false, steps: [] }, false)).toBe(false);
  });

  it('running: the settled prefix steps[..len-1] — the in-flight last step stays out', () => {
    expect(settledSteps(running([step([call('ok')]), step([call(null)])]), false)).toEqual([step([call('ok')])]);
    expect(ladderHidden(running([step([call('ok')]), step([call(null)])]), false)).toBe(false);
    // Same answer for the grouped bubble turn (itemsFromTurns).
    expect(settledSteps({ kind: 'assistant_turn', progressActive: true, steps: [step([]), step([])] }, false)).toHaveLength(1);
  });

  it('the first in-flight step renders ZERO rows (the live region is the only surface)', () => {
    expect(settledSteps(running([step([call(null)])]), false)).toEqual([]);
    expect(ladderHidden(running([step([call(null)])]), false)).toBe(true);
    // Zero steps while armed (reasoning only) → hidden as well.
    expect(ladderHidden(running([]), false)).toBe(true);
    // Open-call fallback fixture, no progress flag.
    expect(ladderHidden({ kind: 'steps', steps: [step([call(null)])] }, false)).toBe(true);
    expect(ladderHidden({ kind: 'steps', steps: [step([call('ok')])] }, false)).toBe(false);
  });

  it('a Say streaming below the list retires the whole running ladder', () => {
    const ladder = running([step([call('ok')]), step([call('ok')])]);
    expect(settledSteps(ladder, false)).toHaveLength(1);
    expect(settledSteps(ladder, true)).toEqual([]);
    expect(ladderHidden(ladder, true)).toBe(true);
    // Not running → never retired, whatever sayStreaming says.
    expect(ladderHidden({ ...ladder, progressActive: false }, true)).toBe(false);
    expect(ladderHidden({ ...ladder, say: [say('done')], sayActive: true }, true)).toBe(false);
    // Only the boolean true retires (undefined / truthy junk is ignored).
    expect(ladderHidden(ladder, undefined)).toBe(false);
    expect(ladderHidden(ladder, 'yes')).toBe(false);
  });
});

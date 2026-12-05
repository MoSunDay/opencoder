// subagentCancel.test.js — the pure two-click arm state machine (TUI
// subagent_cancel.rs parity): a first click arms without firing, the second
// click on the SAME subagent inside CANCEL_ARM_MS fires and clears the arm,
// a lapsed or foreign arm re-arms instead, and after a fire a fresh click
// arms again. The clock is injected, so every case pins `now` explicitly.

import { describe, expect, it } from 'vitest';
import { CANCEL_ARM_MS, nextCancelClick } from './subagentCancel.js';

describe('nextCancelClick', () => {
  it('exposes the 1.5 s TUI arm window', () => {
    expect(CANCEL_ARM_MS).toBe(1500);
  });

  it('a first click arms without firing', () => {
    expect(nextCancelClick(null, 'sa1', 1000)).toEqual({ arm: { callId: 'sa1', armedAt: 1000 }, fire: false });
    // An empty arm object (no callId) can never name the clicked subagent.
    expect(nextCancelClick({}, 'sa1', 1000)).toEqual({ arm: { callId: 'sa1', armedAt: 1000 }, fire: false });
  });

  it('a second click on the same subagent inside the window fires and clears the arm', () => {
    const armed = { callId: 'sa1', armedAt: 1000 };
    expect(nextCancelClick(armed, 'sa1', 1000 + CANCEL_ARM_MS)).toEqual({ arm: null, fire: true });
    expect(nextCancelClick(armed, 'sa1', 1000 + CANCEL_ARM_MS - 1)).toEqual({ arm: null, fire: true });
    expect(nextCancelClick(armed, 'sa1', 1000)).toEqual({ arm: null, fire: true });
  });

  it('a click after the window re-arms instead of firing', () => {
    const armed = { callId: 'sa1', armedAt: 1000 };
    expect(nextCancelClick(armed, 'sa1', 1000 + CANCEL_ARM_MS + 1)).toEqual({
      arm: { callId: 'sa1', armedAt: 2501 },
      fire: false,
    });
  });

  it('a click on a foreign subagent re-arms on it without firing', () => {
    const armed = { callId: 'sa1', armedAt: 1000 };
    expect(nextCancelClick(armed, 'sa2', 1100)).toEqual({ arm: { callId: 'sa2', armedAt: 1100 }, fire: false });
    // Back on the first subagent the foreign arm does not fire either.
    expect(nextCancelClick({ callId: 'sa2', armedAt: 1100 }, 'sa1', 1200)).toEqual({
      arm: { callId: 'sa1', armedAt: 1200 },
      fire: false,
    });
  });

  it('after a fire a fresh click arms again', () => {
    const fired = nextCancelClick({ callId: 'sa1', armedAt: 1000 }, 'sa1', 1200);
    expect(fired.fire).toBe(true);
    expect(nextCancelClick(fired.arm, 'sa1', 1300)).toEqual({ arm: { callId: 'sa1', armedAt: 1300 }, fire: false });
  });

  it('is pure: the arm passed in is never mutated', () => {
    const armed = Object.freeze({ callId: 'sa1', armedAt: 1000 });
    const out = nextCancelClick(armed, 'sa1', 1100);
    expect(out).toEqual({ arm: null, fire: true });
    expect(armed).toEqual({ callId: 'sa1', armedAt: 1000 });
  });
});

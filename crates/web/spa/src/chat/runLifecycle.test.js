import { describe, expect, it } from 'vitest';
import { addSessionId, collectRunningDialogIds, removeSessionId } from './runLifecycle.js';

describe('runLifecycle pure helpers', () => {
  it('adds and removes session ids immutably', () => {
    const empty = new Set();
    const withA = addSessionId(empty, 's1');
    expect(empty.size).toBe(0);
    expect([...withA]).toEqual(['s1']);
    expect(addSessionId(withA, 's1')).toBe(withA);
    expect(addSessionId(withA, '')).toBe(withA);

    const withoutA = removeSessionId(withA, 's1');
    expect(withoutA.size).toBe(0);
    expect([...withA]).toEqual(['s1']);
    expect(removeSessionId(withoutA, 'missing')).toBe(withoutA);
  });

  it('unions server draining flags, background detached sessions, and active busy session', () => {
    const dialogs = [
      { session_id: 's-srv', draining: true },
      { session_id: 's-idle', draining: false },
    ];
    const bg = new Set(['s-bg']);
    const active = collectRunningDialogIds(dialogs, bg, 's-cur', true);
    expect([...active].sort()).toEqual(['s-bg', 's-cur', 's-srv']);

    const idleActive = collectRunningDialogIds(dialogs, bg, 's-cur', false);
    expect([...idleActive].sort()).toEqual(['s-bg', 's-srv']);
  });
});

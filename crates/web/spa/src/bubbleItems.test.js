// bubbleItems.test.js — pure-node mapping rules for the Bubble.List migration
// (no DOM, no JSX). Guards the turn→item contract that transcript.jsx renders
// and the usage footer text that DOM smoke tests assert against.

import { describe, expect, it } from 'vitest';
import { isEmptyTranscript, itemsFromTurns, roleOfTurn, subagentKey, usageLine } from './bubbleItems.js';

describe('itemsFromTurns', () => {
  it('maps a mixed transcript to items with the expected role sequence', () => {
    const turns = [
      { kind: 'text', role: 'user', text: '帮我看看' },
      { kind: 'text', role: 'assistant', text: '好的' },
      { kind: 'think', role: 'assistant', text: '理解需求…' },
      { kind: 'tool', role: 'assistant', name: 'bash', input: 'ls', output: 'x', isError: false, durationMs: 900 },
      { kind: 'sys', text: 'status: running' },
    ];
    const items = itemsFromTurns(turns);
    expect(items).toHaveLength(5);
    expect(items.map((i) => i.role)).toEqual(['user', 'ai', 'think', 'tool', 'sys']);
    // The whole turn object travels as content — contentRender unpacks it.
    expect(items[3].content.name).toBe('bash');
    expect(items[4].content.text).toBe('status: running');
  });

  it('generates stable keys for the same input, unique within one list', () => {
    const turns = [
      { kind: 'text', role: 'user', text: 'a' },
      { kind: 'tool', name: 't1' },
      { kind: 'tool', name: 't2' },
      { kind: 'sys', text: 's' },
    ];
    const first = itemsFromTurns(turns).map((i) => i.key);
    const second = itemsFromTurns(turns).map((i) => i.key);
    expect(first).toEqual(second);
    expect(new Set(first).size).toBe(first.length);
    expect(first[1]).not.toBe(first[2]); // same-kind neighbours stay distinct
  });

  it('keys 🤖 subagent blocks by tool-call id so a re-fold never shifts their identity', () => {
    const block = (id) => ({ kind: 'subagent', id, name: 'explore', status: 'done', events: [], usage: null });
    const live = [
      { kind: 'text', role: 'user', text: 'look around' },
      block('sa1'),
      block('sa2'),
    ];
    // The done rebuild folds the same run with an extra row in front of the
    // blocks: their list positions move, their keys must not.
    const rebuilt = [{ kind: 'text', role: 'user', text: 'look around' }, { kind: 'think', role: 'assistant', text: 'plan' }, block('sa1'), block('sa2')];
    const keysOf = (turns) => itemsFromTurns(turns).filter((i) => i.role === 'subagent').map((i) => i.key);
    expect(keysOf(live)).toEqual(['subagent:sa1', 'subagent:sa2']);
    expect(keysOf(rebuilt)).toEqual(['subagent:sa1', 'subagent:sa2']);
    // Inside an assistant turn (absorbed between the ladder and its Say)
    // the block rides in `say`, still the same object the key is derived from.
    const absorbed = itemsFromTurns([{ kind: 'text', role: 'user', text: 'go' }, { kind: 'steps', role: 'assistant', steps: [] }, block('sa1'), { kind: 'text', role: 'assistant', text: 'all set' }]);
    expect(absorbed[1]).toMatchObject({ role: 'assistantTurn', key: 'assistant-turn:1' });
    expect(absorbed[1].content.say).toMatchObject([{ kind: 'subagent', id: 'sa1' }, { kind: 'text', text: 'all set' }]);
    // Degenerate blocks (no id) fall back to the list position and stay unique.
    expect(subagentKey(block(null), 3)).toBe('subagent:i3');
    expect(subagentKey(block(''), 7)).toBe('subagent:i7');
    expect(subagentKey(null, 0)).toBe('subagent:i0');
    const anon = [{ kind: 'subagent', events: [] }, { kind: 'subagent', events: [] }];
    expect(itemsFromTurns(anon).map((i) => i.key)).toEqual(['subagent:i0', 'subagent:i1']);
    // Every other kind keeps the position key.
    expect(itemsFromTurns([{ kind: 'tool', name: 'bash' }, { kind: 'sys', text: 's' }, { kind: 'tool', name: 'ls' }]).map((i) => i.key))
      .toEqual(['tool:0', 'sys:sys-1', 'tool:1']);
  });

  it('keeps an open text turn producing an ai item', () => {
    const turns = [{ kind: 'text', role: 'assistant', text: 'streaming…', open: true }];
    const items = itemsFromTurns(turns);
    expect(items).toHaveLength(1);
    expect(items[0].role).toBe('ai');
    expect(items[0].content.open).toBe(true);
  });

  it('wraps a steps segment as one visual assistant Turn', () => {
    expect(roleOfTurn({ kind: 'steps' })).toBe('steps');
    expect(roleOfTurn({ kind: 'steps', role: 'assistant' })).toBe('steps');
    // A SETTLED ladder (finished call, no progress flag): a running one with
    // zero settled rows has no bubble at all (see the retire cases below).
    const turn = {
      kind: 'steps',
      role: 'assistant',
      steps: [{ thinking: 'round one', calls: [{ kind: 'tool', name: 'bash', output: 'ok', isError: false }] }],
    };
    const items = itemsFromTurns([{ kind: 'text', role: 'user', text: 'go' }, turn]);
    expect(items).toHaveLength(2);
    expect(items[0].role).toBe('user');
    expect(items[1].role).toBe('assistantTurn');
    expect(items[1].key).toBe('assistant-turn:1');
    expect(items[1].content.steps).toEqual(turn.steps);
    expect(items[1].content.say).toEqual([]);
    // sayActive is always a boolean: false when no steps part carries the
    // sayStreaming flag (snapshot replay turns never do).
    expect(items[1].content.sayActive).toBe(false);
  });

  it('propagates sayActive from the streaming steps part while progressActive still freezes at its Say', () => {
    const streaming = {
      kind: 'steps', role: 'assistant', progressActive: false, sayStreaming: true,
      steps: [{ thinking: 't', calls: [] }],
    };
    const say = { kind: 'text', role: 'assistant', text: 'partial' };
    const items = itemsFromTurns([streaming, say]);
    expect(items[0].content.sayActive).toBe(true);
    // The hasSay → false progressActive override stays untouched: running
    // ownership MOVED to the Say row (sayActive), progress stays frozen.
    expect(items[0].content.progressActive).toBe(false);
    // A live (still-working, say-less) ladder keeps progressActive true and
    // sayActive false (two steps: the in-flight last one leaves one row).
    const armed = {
      kind: 'steps', role: 'assistant', progressActive: true,
      steps: [{ thinking: 't', calls: [] }, { thinking: 'u', calls: [] }],
    };
    const armedItems = itemsFromTurns([armed]);
    expect(armedItems[0].content.progressActive).toBe(true);
    expect(armedItems[0].content.sayActive).toBe(false);
  });

  describe('running-ladder bubble filtering (steps/ladder.js, TUI settled_steps / chat_flatten parity)', () => {
    const running = (steps) => ({ kind: 'steps', role: 'assistant', progressActive: true, steps });

    it('the first in-flight step renders zero rows: no assistantTurn bubble at all', () => {
      expect(itemsFromTurns([running([{ thinking: 't', calls: [] }])])).toEqual([]);
      // Older hand-built turns: the open-call fallback drives the same gate.
      const legacy = { kind: 'steps', role: 'assistant', steps: [{ thinking: 't', calls: [{ output: null }] }] };
      expect(itemsFromTurns([legacy])).toEqual([]);
      // A standalone `steps` item (defensive role) drops the same way.
      expect(itemsFromTurns([{ ...running([{ thinking: 't', calls: [] }]), role: 'user' }])).toEqual([]);
    });

    it('a Say streaming below the list retires EVERY running ladder (sayStreaming)', () => {
      const ladder = running([{ thinking: 't', calls: [] }, { thinking: 'u', calls: [] }]);
      // Without a streaming Say the settled prefix renders (one row).
      expect(itemsFromTurns([ladder])).toHaveLength(1);
      expect(itemsFromTurns([ladder], true)).toEqual([]);
      // Not running (settled) ladders never drop, whatever sayStreaming says.
      const settled = { ...ladder, progressActive: false };
      expect(itemsFromTurns([settled], true)).toHaveLength(1);
      // A ladder with its own Say (sayActive) is not in the running phase.
      const withSay = { ...ladder, progressActive: false, sayStreaming: true };
      expect(itemsFromTurns([withSay, { kind: 'text', role: 'assistant', text: 'say' }], true)).toHaveLength(1);
    });

    it('keeps the bubble when another part still renders (a subagent block absorbed in the run)', () => {
      const subagent = { kind: 'subagent', id: 'sa1', name: 'explore', prompt: 'look', status: 'done', ok: true, summary: 'found', events: [] };
      const items = itemsFromTurns([running([{ thinking: 't', calls: [] }]), subagent], true);
      expect(items).toHaveLength(1);
      expect(items[0].role).toBe('assistantTurn');
      expect(items[0].content.say).toEqual([subagent]);
    });

    it('other turns keep their place around a dropped ladder (keys stay stable)', () => {
      const items = itemsFromTurns([
        { kind: 'text', role: 'user', text: 'go' },
        running([{ thinking: 't', calls: [] }]),
        { kind: 'compaction', text: 'summary' },
      ], true);
      // The dropped ladder still owns its position: neighbours keep the
      // keys they had before the retire (no remount of the user's bubbles).
      expect(items.map((i) => [i.key, i.role])).toEqual([['text:0', 'user'], ['compaction:2', 'compaction']]);
    });
  });

  it('ends the run at its Say: steps + presentation parts + Say are ONE assistant Turn item', () => {
    const steps = { kind: 'steps', role: 'assistant', progressActive: true, steps: [] };
    // Image markers and empty texts are presentation — they ride inside the
    // run and never close it; only the non-empty Say does.
    const image = { kind: 'text', role: 'assistant', text: '[image]', image: true };
    const empty = { kind: 'text', role: 'assistant', text: '' };
    const say = { kind: 'text', role: 'assistant', text: 'done' };
    const items = itemsFromTurns([steps, image, empty, say]);
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ role: 'assistantTurn', key: 'assistant-turn:0' });
    expect(items[0].content.steps).toEqual([]);
    expect(items[0].content.say).toEqual([image, empty, say]);
    expect(items[0].content.progressActive).toBe(false);
  });

  it('absorbs a mid-run sys status row: [steps, sys, say] stays ONE bubble', () => {
    // rules/01 regression (SPA #6): a non-empty mid-run Status (the retry
    // badge) used to land between the ladder and the Say, splitting the
    // assistant Turn into two bubbles. sys rows are presentation — they ride
    // inside the open run like image markers and empty texts.
    const steps = { kind: 'steps', role: 'assistant', progressActive: true, steps: [{ thinking: 't', calls: [] }] };
    const badge = { kind: 'sys', role: 'sys', text: 'retry 1/3' };
    const say = { kind: 'text', role: 'assistant', text: 'done' };
    const items = itemsFromTurns([steps, badge, say]);
    expect(items).toHaveLength(1);
    expect(items[0].role).toBe('assistantTurn');
    expect(items[0].content.steps).toEqual(steps.steps);
    expect(items[0].content.say).toEqual([badge, say]);
  });

  it('keeps a sys row WITHOUT an adjacent open run standalone', () => {
    // A sys row before any assistant part (or after a Say closed the run)
    // still renders as its own centered line — absorption only applies
    // INSIDE an open run.
    const sys = { kind: 'sys', role: 'sys', text: 'note' };
    const say = { kind: 'text', role: 'assistant', text: 'hi' };
    const items = itemsFromTurns([say, sys]);
    expect(items.map((i) => i.role)).toEqual(['ai', 'sys']);
  });

  it('absorbs a subagent block between the ladder and its Say: [steps, subagent, say] stays ONE bubble', () => {
    // TUI parity (chat_steps.rs say_after_group): a `task` call never
    // enters the ladder, so the subagent block it opens sits between the
    // ladder and the Say that closes it. The block is TRANSPARENT to the
    // pair — the run used to end at it, leaving a Say-less `N Steps` bubble
    // above the subagent and a bare ai text bubble below. The block rides in
    // `say`, block order.
    const steps = { kind: 'steps', role: 'assistant', progressActive: true, steps: [{ thinking: 't', calls: [] }] };
    const subagent = { kind: 'subagent', id: 'sa1', name: 'explore', prompt: 'look', status: 'done', ok: true, summary: 'found', events: [] };
    const say = { kind: 'text', role: 'assistant', text: 'done' };
    const items = itemsFromTurns([steps, subagent, say]);
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ role: 'assistantTurn', key: 'assistant-turn:0' });
    expect(items[0].content.steps).toEqual(steps.steps);
    expect(items[0].content.say).toEqual([subagent, say]);
    expect(items[0].content.progressActive).toBe(false);
  });

  it('keeps a subagent block standalone when it is not inside an open run', () => {
    // Before any assistant part, or AFTER the Say closed the run (the
    // dispatch shape [steps, say, subagent]): absorption only applies
    // INSIDE an open run.
    const steps = { kind: 'steps', role: 'assistant', progressActive: false, steps: [{ thinking: 't', calls: [] }] };
    const say = { kind: 'text', role: 'assistant', text: 'done' };
    const subagent = { kind: 'subagent', id: 'sa1', name: 'explore', prompt: 'look', status: 'running', events: [] };
    const before = itemsFromTurns([subagent, { kind: 'text', role: 'user', text: 'go' }]);
    expect(before.map((i) => i.role)).toEqual(['subagent', 'user']);
    const after = itemsFromTurns([steps, say, subagent]);
    expect(after.map((i) => i.role)).toEqual(['assistantTurn', 'subagent']);
    expect(after[0].content.say).toEqual([say]);
    expect(after[1].content).toBe(subagent);
  });

  it('splits [steps, say, steps, say] into two assistant Turn items (one Say each)', () => {
    const a = { kind: 'steps', role: 'assistant', progressActive: false, steps: [{ thinking: 'a', calls: [] }] };
    const mid = { kind: 'text', role: 'assistant', text: 'working' };
    const b = {
      kind: 'steps', role: 'assistant', progressActive: true,
      steps: [{ thinking: 'b', calls: [] }, { thinking: 'b2', calls: [] }],
    };
    const done = { kind: 'text', role: 'assistant', text: 'done' };
    const items = itemsFromTurns([a, mid, b, done]);
    expect(items).toHaveLength(2);
    expect(items.map((i) => i.role)).toEqual(['assistantTurn', 'assistantTurn']);
    // First bubble: its own steps count + its own trailing Say.
    expect(items[0].key).toBe('assistant-turn:0');
    expect(items[0].content.steps).toEqual(a.steps);
    expect(items[0].content.say).toEqual([mid]);
    expect(items[0].content.progressActive).toBe(false);
    // The Say CLOSED the first bubble — the next steps part opens a new one.
    expect(items[1].key).toBe('assistant-turn:2');
    expect(items[1].content.steps).toEqual([...b.steps]);
    expect(items[1].content.say).toEqual([done]);
    expect(items[1].content.progressActive).toBe(false); // its own Say settles it
  });

  it('maps an empty-text think turn and a failed tool turn unchanged', () => {
    const turns = [
      { kind: 'think', role: 'assistant', text: '' },
      { kind: 'tool', role: 'assistant', name: 'result', input: null, output: 'boom', isError: true, durationMs: null },
    ];
    const items = itemsFromTurns(turns);
    expect(items.map((i) => i.role)).toEqual(['think', 'tool']);
    expect(items[0].content.text).toBe('');
    expect(items[1].content.isError).toBe(true);
    expect(items[1].content.durationMs).toBeNull();
  });

  it('degrades gracefully on null/undefined turns', () => {
    expect(itemsFromTurns(null)).toEqual([]);
    expect(itemsFromTurns(undefined)).toEqual([]);
    expect(roleOfTurn(null)).toBe('ai');
    expect(roleOfTurn({})).toBe('ai');
  });
});

describe('usageLine', () => {
  it('formats a complete usage frame like the old UsageFooter', () => {
    expect(usageLine({ input: 10, output: 5, total: 15, contextWindow: 100 }))
      .toBe('▲ in 10  ▼ out 5  Σ 15 · 上下文 15%');
  });

  it('omits the context clause when contextWindow is missing', () => {
    expect(usageLine({ input: 1, output: 2, total: 3 })).toBe('▲ in 1  ▼ out 2  Σ 3');
    expect(usageLine({ input: 1, output: 2, total: 3, contextWindow: 0 }))
      .toBe('▲ in 1  ▼ out 2  Σ 3');
  });

  it('fills 0 placeholders for missing fields and null usage', () => {
    expect(usageLine({})).toBe('▲ in 0  ▼ out 0  Σ 0');
    expect(usageLine({ input: 7 })).toBe('▲ in 7  ▼ out 0  Σ 0');
    expect(usageLine(null)).toBe('▲ in 0  ▼ out 0  Σ 0');
    expect(usageLine(undefined)).toBe('▲ in 0  ▼ out 0  Σ 0');
  });

  it('caps the context percentage at 999%', () => {
    const line = usageLine({ input: 99999, output: 0, total: 99999, contextWindow: 10 });
    expect(line).toContain('上下文 999%');
  });
});

describe('isEmptyTranscript', () => {
  it('is empty only without turns and without usage', () => {
    expect(isEmptyTranscript([], null)).toBe(true);
    expect(isEmptyTranscript(undefined, null)).toBe(true);
    expect(isEmptyTranscript([], {})).toBe(false); // usage chip still shows
    expect(isEmptyTranscript([{ kind: 'sys', text: 'x' }], null)).toBe(false);
  });
});

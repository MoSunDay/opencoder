// reduce.subagentCarry.test.js — pure tests for carrySubagentLive (reduce.js):
// the live fold state of a 🤖 block (child events / usage / streaming Say)
// travels across a store-snapshot rebuild by tool-call id, so the done
// reload, the fleet completion and the resync rebuild never blank an
// expanded block. The record stays the durable source of status / summary.

import { describe, expect, it } from 'vitest';
import { carrySubagentLive, emptyStream, reduceFrame, snapshotTurns } from './reduce.js';

describe('carrySubagentLive (live block internals across a snapshot rebuild)', () => {
  const start = { event: 'subagent_start', data: { id: 'sa1', kind: 'explore', prompt: 'scan the tree', child_session_id: 'child-9' } };
  const child = (event, at) => ({ event: 'subagent_child', data: { id: 'sa1', event } });
  /// A live run whose block already folded a Say, a tool call and usage.
  const liveDone = () => {
    let st = reduceFrame(emptyStream(), start, 0);
    st = reduceFrame(st, child({ TextDelta: 'child says hi' }, 1), 1);
    st = reduceFrame(st, child({ ToolStart: { id: 't1', name: 'ls', input: { path: '.' } } }, 2), 2);
    st = reduceFrame(st, child({ LlmUsage: { input_tokens: 3, output_tokens: 4, total_tokens: 7 } }, 3), 3);
    return reduceFrame(st, { event: 'subagent_end', data: { id: 'sa1', ok: true, cancelled: false, summary: 'found 3 files' } }, 4);
  };
  // The store snapshot of the same run: the task call + its result row.
  const MESSAGES = [
    { role: 'user', blocks: [{ kind: 'text', text: 'look around' }] },
    { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'sa1', name: 'task', input: { prompt: 'scan the tree', kind: 'explore' } }] },
    { role: 'tool', blocks: [{ kind: 'tool_result', tool_use_id: 'sa1', output: 'found 3 files', is_error: false }] },
    { role: 'assistant', blocks: [{ kind: 'text', text: 'all set' }] },
  ];
  const RECORDS = [{ id: 'sa1', kind: 'explore', status: 'completed', child_session_id: 'child-9', result: 'found 3 files', ok: true, created_at: 1700000000123 }];
  const rebuilt = () => snapshotTurns(MESSAGES, {}, RECORDS).turns;

  it('a done rebuild keeps the child events / usage the live fold accumulated', () => {
    const live = liveDone();
    expect(live.turns[0].events).toHaveLength(2);
    const fromSnapshot = rebuilt();
    expect(fromSnapshot[1]).toMatchObject({ kind: 'subagent', id: 'sa1', events: [], usage: null });
    const merged = carrySubagentLive(fromSnapshot, live.turns);
    expect(merged).not.toBe(fromSnapshot);
    expect(merged[1]).toMatchObject({
      kind: 'subagent', id: 'sa1', status: 'done', ok: true, summary: 'found 3 files', childSessionId: 'child-9',
      events: live.turns[0].events, usage: { input: 3, output: 4, total: 7 }, pendingSay: '',
    });
    // Every other turn is the rebuilt one, untouched (same object).
    expect(merged[0]).toBe(fromSnapshot[0]);
    expect(merged[2]).toBe(fromSnapshot[2]);
    // The snapshot fold itself is never mutated.
    expect(fromSnapshot[1].events).toEqual([]);
    expect(live.turns[0].events).toHaveLength(2);
  });

  it('keeps the record as the durable source of status / ok / summary', () => {
    // Live block still `running` (the end frame was never folded) while the
    // record already says completed: the rebuilt status/summary win, the
    // child events ride along.
    let st = reduceFrame(emptyStream(), start, 0);
    st = reduceFrame(st, child({ TextDelta: 'partial child say' }, 1), 1);
    const merged = carrySubagentLive(rebuilt(), st.turns);
    expect(merged[1]).toMatchObject({ status: 'done', ok: true, summary: 'found 3 files' });
    // A streaming child Say on a block the record closed lands as text —
    // exactly the subagent_end seal — instead of dangling as "streaming".
    expect(merged[1].pendingSay).toBe('');
    expect(merged[1].events).toMatchObject([{ kind: 'text', role: 'assistant', text: 'partial child say' }]);
  });

  it('a still-running block keeps its streaming Say across a resync rebuild', () => {
    const running = [{ ...RECORDS[0], status: 'running', ok: null, result: null }];
    let st = reduceFrame(emptyStream(), start, 0);
    st = reduceFrame(st, child({ TextDelta: 'streaming child say' }, 1), 1);
    expect(st.turns[0].pendingSay).toBe('streaming child say');
    const merged = carrySubagentLive(snapshotTurns(MESSAGES, {}, running).turns, st.turns);
    expect(merged[1]).toMatchObject({ status: 'running', pendingSay: 'streaming child say', events: [] });
    // Frames after the resync keep folding into the carried block.
    const next = reduceFrame({ ...emptyStream(), turns: merged }, child({ LlmRoundEnd: 'x' }, 2), 2);
    expect(next.turns[1].events).toMatchObject([{ kind: 'text', text: 'streaming child say' }]);
  });

  it('passes unknown ids, empty live state and degenerate inputs through', () => {
    const fromSnapshot = rebuilt();
    // No live block with that id → the rebuilt array itself.
    const other = liveDone();
    other.turns[0].id = 'other';
    expect(carrySubagentLive(fromSnapshot, other.turns)).toBe(fromSnapshot);
    // A live block with nothing folded (events / usage / Say) → nothing to carry.
    const bare = reduceFrame(emptyStream(), start, 0);
    expect(carrySubagentLive(fromSnapshot, bare.turns)).toBe(fromSnapshot);
    expect(carrySubagentLive(fromSnapshot, [])).toBe(fromSnapshot);
    expect(carrySubagentLive(fromSnapshot, null)).toBe(fromSnapshot);
    expect(carrySubagentLive([], liveDone().turns)).toEqual([]);
    expect(carrySubagentLive(null, liveDone().turns)).toEqual([]);
  });
});

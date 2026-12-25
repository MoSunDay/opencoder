import { describe, expect, it } from 'vitest';
import { performance } from 'node:perf_hooks';
import { emptyStream, reduceFrame, turnsFromMessages } from '../reduce.js';
import {
  clearTurnsSnapshotCache,
  fastBgShellIndex,
  fastClearSayStreaming,
  fastFlushPendingThink,
  fastSubagentIndex,
} from './fastPath.js';
import { clearSayStreaming, flushPendingThink } from '../steps/reducer.js';

function legacySubagentIndex(turns, id) {
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i] && turns[i].kind === 'subagent' && turns[i].id === id) return i;
  }
  return -1;
}

function legacyBgShellIndex(turns, id) {
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i] && turns[i].kind === 'bg_shell' && turns[i].id === id) return i;
  }
  return -1;
}

function buildLargeMessages(count) {
  const msgs = [];
  for (let i = 0; i < count; i += 1) {
    if (i % 2 === 0) {
      msgs.push({
        id: `u-${i}`,
        role: 'user',
        created_at: 1700000000000 + i * 1000,
        blocks: [{ kind: 'text', text: `prompt #${i}` }],
      });
    } else {
      msgs.push({
        id: `a-${i}`,
        role: 'assistant',
        created_at: 1700000000000 + i * 1000 + 400,
        blocks: [
          { kind: 'reasoning', text: `think #${i}` },
          { kind: 'tool_use', id: `call-${i}`, name: 'read_file', input: { path: `src/f${i}.rs` } },
          { kind: 'tool_result', tool_use_id: `call-${i}`, content: `content ${i}`, is_error: false },
          { kind: 'text', text: `answer #${i}` },
        ],
      });
    }
  }
  return msgs;
}

describe('reduce/fastPath O(1) indexes, memoization, and A/B benchmarks', () => {
  it('matches linear scan semantics across subagent, bgShell, sayStreaming, and legacy think turns', () => {
    let state = emptyStream();
    for (let i = 0; i < 40; i += 1) {
      state = reduceFrame(state, { event: 'queue_consumed', data: { text: `u${i}` } }, i * 10);
      state = reduceFrame(state, { event: 'text_delta', data: { text: `a${i}` } }, i * 10 + 1);
      state = reduceFrame(state, { event: 'llm_round_end', data: {} }, i * 10 + 2);
    }
    state = reduceFrame(state, { event: 'subagent_start', data: { id: 'sub-1', kind: 'research', prompt: 'scan' } }, 500);
    state = reduceFrame(state, { event: 'bg_shell_start', data: { id: 'bg-1', command: 'sleep 1' } }, 501);
    for (let j = 0; j < 20; j += 1) {
      state = reduceFrame(state, { event: 'queue_consumed', data: { text: `tail-${j}` } }, 600 + j);
    }
    expect(fastSubagentIndex(state.turns, 'sub-1')).toBe(legacySubagentIndex(state.turns, 'sub-1'));
    expect(fastBgShellIndex(state.turns, 'bg-1')).toBe(legacyBgShellIndex(state.turns, 'bg-1'));

    state = reduceFrame(state, {
      event: 'subagent_child',
      data: { id: 'sub-1', event: { TextDelta: 'hello child' } },
    }, 700);
    const subIdx = fastSubagentIndex(state.turns, 'sub-1');
    expect(state.turns[subIdx].pendingSay).toBe('hello child');

    expect(fastClearSayStreaming(state.turns, clearSayStreaming)).toBe(state.turns);
    expect(fastFlushPendingThink(state.turns, flushPendingThink)).toBe(state.turns);

    const legacyState = [...state.turns, { kind: 'think', role: 'assistant', text: 'old-thought' }];
    expect(fastFlushPendingThink(legacyState, flushPendingThink)).toEqual(flushPendingThink(legacyState));

    state = reduceFrame(state, { event: 'bg_shell_end', data: { id: 'bg-1', ok: true, exit_code: 0 } }, 710);
    expect(state.turns[fastBgShellIndex(state.turns, 'bg-1')].status).toBe('completed');
  });

  it('memoized turnsFromMessages matches uncached rebuild across appends, tool_result backfills, and compaction', () => {
    clearTurnsSnapshotCache();
    const base = buildLargeMessages(60);
    const first = turnsFromMessages(base);

    const withToolUse = [
      ...base,
      { id: 'a-tool', role: 'assistant', created_at: 1700099000000, blocks: [{ kind: 'tool_use', id: 'late-call', name: 'bash', input: { cmd: 'ls' } }] },
    ];
    const t2 = turnsFromMessages(withToolUse);
    const withToolResult = [
      ...withToolUse,
      { id: 't-res', role: 'tool', created_at: 1700099000500, blocks: [{ kind: 'tool_result', tool_use_id: 'late-call', content: 'ok', is_error: false }] },
    ];
    const incremental = turnsFromMessages(withToolResult);
    clearTurnsSnapshotCache();
    const fresh = turnsFromMessages(withToolResult);
    expect(incremental).toEqual(fresh);
    expect(first.length).toBeGreaterThan(50);
    expect(t2.length).toBeGreaterThan(first.length);

    const withCompaction = [
      ...withToolResult,
      { id: 'c-1', role: 'user', blocks: [{ kind: 'text', text: '[compaction summary]\ncondensed' }] },
    ];
    const incComp = turnsFromMessages(withCompaction);
    clearTurnsSnapshotCache();
    const freshComp = turnsFromMessages(withCompaction);
    expect(incComp).toEqual(freshComp);
  });

  it('achieves >= 20x speedup on 1,000-turn streaming lookups/settle and incremental turnsFromMessages', () => {
    const turns = [];
    turns.push({ kind: 'subagent', id: 'sub-early', name: 'research', status: 'running', events: [], pendingSay: '' });
    turns.push({ kind: 'bg_shell', id: 'bg-early', status: 'running', command: 'dev' });
    for (let i = 0; i < 1000; i += 1) {
      turns.push({ kind: 'text', role: i % 2 === 0 ? 'user' : 'assistant', text: `turn ${i}` });
    }
    const FRAMES = 2000;

    for (let w = 0; w < 100; w += 1) {
      legacySubagentIndex(turns, 'sub-early');
      fastSubagentIndex(turns, 'sub-early');
      clearSayStreaming(turns);
      fastClearSayStreaming(turns, clearSayStreaming);
      flushPendingThink(turns);
      fastFlushPendingThink(turns, flushPendingThink);
    }

    const tOldFrame = performance.now();
    let checkOld = 0;
    for (let f = 0; f < FRAMES; f += 1) {
      checkOld += legacySubagentIndex(turns, 'sub-early');
      checkOld += legacyBgShellIndex(turns, 'bg-early');
      checkOld += clearSayStreaming(turns).length;
      checkOld += flushPendingThink(turns).length;
    }
    const oldFrameMs = performance.now() - tOldFrame;

    const tNewFrame = performance.now();
    let checkNew = 0;
    for (let f = 0; f < FRAMES; f += 1) {
      checkNew += fastSubagentIndex(turns, 'sub-early');
      checkNew += fastBgShellIndex(turns, 'bg-early');
      checkNew += fastClearSayStreaming(turns, clearSayStreaming).length;
      checkNew += fastFlushPendingThink(turns, flushPendingThink).length;
    }
    const newFrameMs = performance.now() - tNewFrame;
    expect(checkNew).toBe(checkOld);
    const frameSpeedup = oldFrameMs / Math.max(newFrameMs, 1e-6);

    const baseMsgs = buildLargeMessages(1000);
    const POLLS = 20;
    const pollSeries = [];
    let cur = baseMsgs;
    for (let p = 0; p < POLLS; p += 1) {
      cur = [
        ...cur,
        { id: `inc-${p}`, role: 'assistant', created_at: 1700500000000 + p * 100, blocks: [{ kind: 'text', text: `delta ${p}` }] },
      ];
      pollSeries.push(cur);
    }

    for (let w = 0; w < 3; w += 1) {
      clearTurnsSnapshotCache();
      turnsFromMessages(baseMsgs);
      turnsFromMessages(pollSeries[0]);
    }
    const tOldSnap = performance.now();
    let oldLen = 0;
    for (let p = 0; p < POLLS; p += 1) {
      clearTurnsSnapshotCache();
      oldLen += turnsFromMessages(pollSeries[p]).length;
    }
    const oldSnapMs = performance.now() - tOldSnap;

    clearTurnsSnapshotCache();
    turnsFromMessages(baseMsgs);
    const tNewSnap = performance.now();
    let newLen = 0;
    for (let p = 0; p < POLLS; p += 1) {
      newLen += turnsFromMessages(pollSeries[p]).length;
    }
    const newSnapMs = performance.now() - tNewSnap;
    expect(newLen).toBe(oldLen);
    const snapSpeedup = oldSnapMs / Math.max(newSnapMs, 1e-6);

    const bench = {
      streaming_1k_turns_2k_frames: {
        legacy_ms: Math.round(oldFrameMs * 1000) / 1000,
        fast_path_ms: Math.round(newFrameMs * 1000) / 1000,
        speedup: Math.round(frameSpeedup * 100) / 100,
      },
      incremental_turns_from_messages_1k_x_20: {
        legacy_ms: Math.round(oldSnapMs * 1000) / 1000,
        memoized_ms: Math.round(newSnapMs * 1000) / 1000,
        speedup: Math.round(snapSpeedup * 100) / 100,
      },
    };
    console.log(`BENCH_JSON:${JSON.stringify(bench)}`);
    expect(frameSpeedup).toBeGreaterThanOrEqual(20);
    expect(snapSpeedup).toBeGreaterThanOrEqual(20);
  });
});

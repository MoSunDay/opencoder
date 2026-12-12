import { describe, expect, it } from 'vitest';
import {
  formatSubtaskSummaryAppend,
  mergeSubtasks,
  normalizeSubagentStatus,
  subtaskCountsOf,
  subtaskToTurn,
} from './subtasksModel.js';

describe('subtasksModel pure helpers', () => {
  it('normalizes storage statuses to UI statuses', () => {
    expect(normalizeSubagentStatus('completed')).toBe('done');
    expect(normalizeSubagentStatus('failed')).toBe('error');
    expect(normalizeSubagentStatus('cancelled')).toBe('cancelled');
    expect(normalizeSubagentStatus('running')).toBe('running');
  });

  it('merges persisted subagent records with live stream turns and calculates duration', () => {
    const records = [
      {
        id: 't1',
        kind: 'explore',
        name: 'swift-fox',
        status: 'running',
        child_session_id: 'c1',
        prompt: 'scan files',
        result: null,
        created_at: 10_000,
        updated_at: 10_000,
      },
      {
        id: 't2',
        kind: 'build',
        name: null,
        status: 'completed',
        child_session_id: 'c2',
        prompt: 'run tests',
        result: 'all 12 passed',
        ok: true,
        created_at: 10_000,
        updated_at: 25_000,
      },
    ];
    const liveTurns = [
      {
        kind: 'subagent',
        id: 't1',
        name: 'swift-fox',
        status: 'running',
        usage: { total: 4200 },
        events: [{ kind: 'text', role: 'assistant', text: 'working...' }],
      },
      {
        kind: 'subagent',
        id: 't3-live',
        name: 'eager-owl',
        status: 'running',
        childSessionId: 'c3',
        startedAt: 20_000,
      },
    ];
    const merged = mergeSubtasks(records, liveTurns, 30_000);
    expect(merged.map((m) => m.id)).toEqual(['t1', 't2', 't3-live']);
    expect(merged[0]).toMatchObject({ name: 'swift-fox', durationText: '20s', usage: { total: 4200 } });
    expect(merged[1]).toMatchObject({ name: 'build', status: 'done', durationText: '15s', summary: 'all 12 passed' });
    expect(merged[2]).toMatchObject({ name: 'eager-owl', durationText: '10s' });

    const turn = subtaskToTurn(merged[0]);
    expect(turn).toMatchObject({ kind: 'subagent', id: 't1', childSessionId: 'c1', status: 'running' });
    expect(formatSubtaskSummaryAppend(merged[1])).toBe('【子任务 build 摘要】\nall 12 passed');
    expect(formatSubtaskSummaryAppend(merged[0])).toBe('');
    expect(subtaskCountsOf(liveTurns)).toEqual({ total: 2, running: 2 });
  });
});

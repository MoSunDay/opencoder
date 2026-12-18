// vitest unit tests for pure chat/bgModel.js (no DOM, no class).
import { describe, expect, it } from 'vitest';
import {
  bgShellCountsOf,
  bgStatusColor,
  bgStatusLabel,
  formatOutputBytes,
  mergeBgShells,
  mergeOutputPage,
  normalizeBgStatus,
} from './bgModel.js';

describe('bgModel status & byte helpers', () => {
  it('normalizes status strings and labels exit codes', () => {
    expect(normalizeBgStatus('running')).toBe('running');
    expect(normalizeBgStatus('completed')).toBe('completed');
    expect(normalizeBgStatus('done')).toBe('completed');
    expect(normalizeBgStatus('failed')).toBe('failed');
    expect(normalizeBgStatus('cancelled')).toBe('cancelled');
    expect(normalizeBgStatus('running', false, true)).toBe('cancelled');

    expect(bgStatusColor('running')).toBe('processing');
    expect(bgStatusColor('completed')).toBe('success');
    expect(bgStatusColor('failed')).toBe('error');
    expect(bgStatusColor('cancelled')).toBe('default');

    expect(bgStatusLabel('completed', 0)).toBe('完成 (exit 0)');
    expect(bgStatusLabel('failed', 2)).toBe('失败 (exit 2)');
    expect(bgStatusLabel('cancelled', null)).toBe('已终止');
    expect(formatOutputBytes(0)).toBe('0 B');
    expect(formatOutputBytes(2048)).toBe('2.0 KB');
  });
});

describe('mergeBgShells', () => {
  it('merges persisted records with live SSE turns and sorts running-first newest-first', () => {
    const now = 20_000;
    const records = [
      {
        id: 'bg_done_old',
        command: 'echo old',
        status: 'completed',
        exit_code: 0,
        output_bytes: 64,
        started_at: 1_000,
        completed_at: 4_000,
        summary: 'old ok',
      },
      {
        id: 'bg_run_1',
        command: 'cargo test',
        status: 'running',
        output_bytes: 1536,
        started_at: 10_000,
      },
      {
        id: 'bg_done_new',
        command: 'npm test',
        status: 'failed',
        exit_code: 1,
        output_bytes: 256,
        started_at: 8_000,
        completed_at: 9_000,
      },
    ];
    const liveTurns = [
      {
        kind: 'bg_shell',
        id: 'bg_run_2',
        command: 'python3 serve.py',
        status: 'running',
        startedAt: 15_000,
      },
      {
        kind: 'bg_shell',
        id: 'bg_run_1',
        command: 'cargo test',
        status: 'completed',
        ok: true,
        exitCode: 0,
        startedAt: 10_000,
        completedAt: 18_000,
        summary: 'tests passed',
      },
    ];

    const rows = mergeBgShells(records, liveTurns, now);
    expect(rows.map((r) => r.id)).toEqual(['bg_run_2', 'bg_run_1', 'bg_done_new', 'bg_done_old']);
    expect(rows[0].status).toBe('running');
    expect(rows[0].durationMs).toBe(5_000);
    expect(rows[1].status).toBe('completed');
    expect(rows[1].summary).toBe('tests passed');
    expect(rows[1].exitCode).toBe(0);
    expect(rows[1].durationMs).toBe(8_000);
    expect(rows[1].bytesText).toBe('1.5 KB');
  });
});

describe('mergeOutputPage & bgShellCountsOf', () => {
  it('replaces on page 1 and appends on subsequent paginated offsets', () => {
    const p1 = mergeOutputPage(null, {
      content: 'line 1\nline 2',
      total_lines: 4,
      offset: 1,
      limit: 2,
      has_more: true,
      status: 'running',
    });
    expect(p1.content).toBe('line 1\nline 2');
    expect(p1.nextOffset).toBe(3);
    expect(p1.hasMore).toBe(true);

    const p2 = mergeOutputPage(p1, {
      content: 'line 3\nline 4',
      total_lines: 4,
      offset: 3,
      limit: 2,
      has_more: false,
      status: 'completed',
      exit_code: 0,
    });
    expect(p2.content).toBe('line 1\nline 2\nline 3\nline 4');
    expect(p2.loadedLines).toBe(4);
    expect(p2.hasMore).toBe(false);
    expect(p2.status).toBe('completed');
    expect(p2.exitCode).toBe(0);
  });

  it('counts total and running bg_shell turns', () => {
    expect(bgShellCountsOf([
      { kind: 'bg_shell', id: 'a', status: 'running' },
      { kind: 'bg_shell', id: 'b', status: 'completed' },
      { kind: 'subagent', id: 's', status: 'running' },
    ])).toEqual({ total: 2, running: 1 });
  });
});

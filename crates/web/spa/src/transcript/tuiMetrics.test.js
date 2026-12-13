import { describe, expect, it } from 'vitest';
import { emptyStream, reduceFrame } from '../reduce.js';
import {
  countSubagents,
  formatTokensCostM,
  lastTurnDurationFromMessages,
  tokensTotalFromMessages,
} from './tuiMetrics.js';

describe('formatTokensCostM (TUI fmt::format_tokens_cost_m parity)', () => {
  it('formats 0 cleanly and renders millions with 3 decimals floored at 0.001m', () => {
    expect(formatTokensCostM(0)).toBe('0');
    expect(formatTokensCostM(50)).toBe('0.001m');
    expect(formatTokensCostM(514_625)).toBe('0.515m');
    expect(formatTokensCostM(1_250_000)).toBe('1.250m');
  });
});

describe('tokensTotalFromMessages & lastTurnDurationFromMessages', () => {
  it('sums all persisted rounds including pre-compaction history and floors against regression', () => {
    const msgs = [
      { role: 'user', created_at: 1000, blocks: [{ kind: 'text', text: 'q1' }] },
      { role: 'assistant', created_at: 4000, usage: { total_tokens: 12_000 }, blocks: [] },
      { role: 'user', created_at: 10_000, blocks: [{ kind: 'text', text: 'q2' }] },
      { role: 'assistant', created_at: 28_000, usage: { total_tokens: 40_279 }, blocks: [] },
    ];
    expect(tokensTotalFromMessages(msgs)).toBe(52_279);
    expect(tokensTotalFromMessages(msgs, null, 80_000)).toBe(80_000);
    expect(lastTurnDurationFromMessages(msgs)).toBe(18_000);
  });

  it('tracks live tokensTotal across llm_usage, sidecar_usage, and subagent_child plus round/turn timers', () => {
    let s = emptyStream();
    s = reduceFrame(s, { event: 'llm_round_start', data: { started_at_ms: 1000 } }, 1000);
    expect(s.roundStartedAt).toBe(1000);
    expect(s.turnStartedAt).toBe(1000);
    s = reduceFrame(s, { event: 'llm_usage', data: { total_tokens: 10_000 } }, 3000);
    s = reduceFrame(s, { event: 'sidecar_usage', data: { total_tokens: 2_500 } }, 3500);
    s = reduceFrame(s, { event: 'llm_round_end', data: {} }, 5000);
    expect(s.roundStartedAt).toBeNull();
    expect(s.frozenRoundMs).toBe(4000);
    expect(s.usage.total).toBe(10_000);
    expect(s.tokensTotal).toBe(12_500);

    s = reduceFrame(s, { event: 'done', data: {} }, 9000);
    expect(s.lastTurnMs).toBe(8000);
    expect(s.roundStartedAt).toBeNull();
    expect(s.turnStartedAt).toBeNull();
  });

  it('counts done/total subagent turns cleanly', () => {
    expect(countSubagents([
      { kind: 'subagent', status: 'done' },
      { kind: 'subagent', status: 'running' },
      { kind: 'text', role: 'assistant', text: 'hi' },
    ])).toEqual({ done: 1, total: 2 });
  });
});

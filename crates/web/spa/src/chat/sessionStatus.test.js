import { describe, expect, it } from 'vitest';
import {
  contextHealth,
  enqueuePendingModelPick,
  formatRunDuration,
  formatTokensCompact,
  reconcilePendingModelPick,
  shortModelName,
  tuiContextMeter,
} from './sessionStatus.js';

describe('shortModelName', () => {
  it('strips provider prefix and handles bare or empty inputs', () => {
    expect(shortModelName('openai/gpt-5')).toBe('gpt-5');
    expect(shortModelName('org/sub/claude-sonnet')).toBe('claude-sonnet');
    expect(shortModelName('glm-5.2')).toBe('glm-5.2');
    expect(shortModelName('  ')).toBe('');
    expect(shortModelName(null)).toBe('');
  });
});

describe('formatTokensCompact & formatRunDuration', () => {
  it('formats token counts matching TUI fmt::format_tokens_compact', () => {
    expect(formatTokensCompact(0)).toBe('0');
    expect(formatTokensCompact(999)).toBe('999');
    expect(formatTokensCompact(1000)).toBe('1k');
    expect(formatTokensCompact(5000)).toBe('5k');
    expect(formatTokensCompact(12500)).toBe('12.5k');
    expect(formatTokensCompact(200000)).toBe('200k');
    expect(formatTokensCompact(1_500_000)).toBe('1.5m');
    expect(formatTokensCompact(-5)).toBe('0');
    expect(formatTokensCompact(Number.NaN)).toBe('0');
  });

  it('formats elapsed run durations matching TUI fmt::format_run_duration', () => {
    expect(formatRunDuration(0)).toBe('0s');
    expect(formatRunDuration(999)).toBe('0s');
    expect(formatRunDuration(1000)).toBe('1s');
    expect(formatRunDuration(65_000)).toBe('1m5s');
    expect(formatRunDuration(3_661_000)).toBe('1h1m1s');
    expect(formatRunDuration(-100)).toBe('0s');
  });
});

describe('contextHealth', () => {
  it('returns green 0% TUI placeholder with context limit when no usage has arrived yet', () => {
    const h = contextHealth(null, 1_000_000, 120_000);
    expect(h).toMatchObject({
      used: null,
      pct: 0,
      level: 'ok',
      suggestCompact: false,
      usedText: '—',
      limitText: '1m',
      thresholdText: '120k',
    });
  });

  it('uses compactionThreshold as thr denominator while formatting ctx against contextLimit', () => {
    const ok = contextHealth({ total: 40_279 }, 1_000_000, 120_000);
    expect(ok).toMatchObject({
      used: 40_279,
      pct: 34,
      level: 'ok',
      suggestCompact: false,
      usedText: '40.28k',
      limitText: '1m',
      thresholdText: '120k',
    });
    const high = contextHealth({ total: 100_000 }, 1_000_000, 120_000);
    expect(high).toMatchObject({
      pct: 83,
      level: 'error',
      suggestCompact: true,
      usedText: '100k',
      limitText: '1m',
      thresholdText: '120k',
    });
  });

  it('returns neutral compact tokens when both threshold and context window are unknown', () => {
    const h = contextHealth({ input: 3000, output: 2000, total: 5000, contextWindow: null });
    expect(h).toMatchObject({ used: 5000, pct: null, level: 'neutral', suggestCompact: false, usedText: '5k', limitText: null });
  });

  it('splits ok / warning / error thresholds at 40% and 80% with compact hint above 80%', () => {
    expect(contextHealth({ total: 80_000, contextWindow: 200_000 })).toMatchObject({ pct: 40, level: 'ok', suggestCompact: false });
    expect(contextHealth({ total: 82_000, contextWindow: 200_000 })).toMatchObject({ pct: 41, level: 'warning', suggestCompact: false });
    expect(contextHealth({ total: 160_000, contextWindow: 200_000 })).toMatchObject({ pct: 80, level: 'warning', suggestCompact: false });
    expect(contextHealth({ total: 162_000, contextWindow: 200_000 })).toMatchObject({ pct: 81, level: 'error', suggestCompact: true });
    expect(contextHealth({ total: 260_000, contextWindow: 200_000 })).toMatchObject({ pct: 100, level: 'error', suggestCompact: true });
  });
});

describe('pending model pick reconciliation', () => {
  it('enqueues immutably and reconciles applied, refused, switched, and unrelated frames', () => {
    const base = [];
    const one = enqueuePendingModelPick(base, 'openai/gpt-5');
    const two = enqueuePendingModelPick(one, 'anthropic/claude-4');
    expect(base).toEqual([]);
    expect(two).toEqual([{ model: 'openai/gpt-5' }, { model: 'anthropic/claude-4' }]);

    const ignored = reconcilePendingModelPick(two, { event: 'text_delta', data: { text: 'hi' } });
    expect(ignored).toEqual({ list: two, appliedModel: null });

    const applied = reconcilePendingModelPick(two, {
      event: 'model_override_applied',
      data: { mode: 'act', model: 'openai/gpt-5', error: null },
    });
    expect(applied).toEqual({ list: [{ model: 'anthropic/claude-4' }], appliedModel: 'openai/gpt-5' });

    const refused = reconcilePendingModelPick(applied.list, {
      event: 'model_override_applied',
      data: { mode: 'act', model: 'anthropic/claude-4', error: 'unknown model' },
    });
    expect(refused).toEqual({ list: [], appliedModel: null });

    const switched = reconcilePendingModelPick([{ model: 'm-next' }], {
      event: 'model_switched',
      data: { model: 'm-next' },
    });
    expect(switched).toEqual({ list: [], appliedModel: 'm-next' });
  });
});

describe('tuiContextMeter', () => {
  it('renders exact 10-cell bar matching crates/tui/src/theme.rs::context_meter', () => {
    expect(tuiContextMeter(0)).toBe('▱▱▱▱▱▱▱▱▱▱');
    expect(tuiContextMeter(9)).toBe('▱▱▱▱▱▱▱▱▱▱');
    expect(tuiContextMeter(10)).toBe('▰▱▱▱▱▱▱▱▱▱');
    expect(tuiContextMeter(30)).toBe('▰▰▰▱▱▱▱▱▱▱');
    expect(tuiContextMeter(85)).toBe('▰▰▰▰▰▰▰▰▱▱');
    expect(tuiContextMeter(100)).toBe('▰▰▰▰▰▰▰▰▰▰');
    expect(tuiContextMeter(null)).toBe('▱▱▱▱▱▱▱▱▱▱');
  });
});

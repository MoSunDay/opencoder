// @vitest-environment jsdom
// useMediaQuery.test.js — 媒体查询 hook 契约的行为守卫：命中 / 未命中的首帧
// 快照、change 事件驱动重渲染、query 变化重新订阅、卸载摘除监听、
// window.matchMedia 缺失时回落 false。

import '../test/setup-dom.js';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, renderHook } from '@testing-library/react';
import { NARROW_SCREEN_QUERY, useMediaQuery } from './useMediaQuery.js';

const COARSE = '(pointer: coarse)';

/// 可控的假 matchMedia：change 监听按 query 归档（浏览器里同一 query 的多次
/// matchMedia 返回的是同一状态的列表），`setMatches(query, value)` 回放一次
/// change 事件给该 query 的全部监听。
function installMatchMedia(matchesFor) {
  const state = { matches: new Map(), listeners: new Map(), calls: [] };
  vi.spyOn(window, 'matchMedia').mockImplementation((query) => {
    state.calls.push(String(query));
    if (!state.listeners.has(query)) state.listeners.set(query, new Set());
    return {
      media: String(query),
      get matches() { return state.matches.get(query) ?? Boolean(matchesFor(query)); },
      addEventListener: (type, fn) => { if (type === 'change') state.listeners.get(query).add(fn); },
      removeEventListener: (type, fn) => { if (type === 'change') state.listeners.get(query).delete(fn); },
    };
  });
  state.setMatches = (query, value) => {
    state.matches.set(query, value);
    for (const fn of state.listeners.get(query) || []) fn({ matches: value });
  };
  state.listenerCount = (query) => state.listeners.get(query)?.size ?? 0;
  return state;
}

afterEach(() => { vi.restoreAllMocks(); });

describe('useMediaQuery', () => {
  it('returns the current match on the first render (match → true)', () => {
    const state = installMatchMedia((query) => query === NARROW_SCREEN_QUERY);
    const { result } = renderHook(() => useMediaQuery(NARROW_SCREEN_QUERY));
    expect(result.current).toBe(true);
    expect(state.calls).toContain(NARROW_SCREEN_QUERY);
  });

  it('returns false when the query does not match', () => {
    installMatchMedia((query) => query === COARSE);
    const { result } = renderHook(() => useMediaQuery(NARROW_SCREEN_QUERY));
    expect(result.current).toBe(false);
  });

  it('re-renders when the query result changes (change event)', () => {
    const state = installMatchMedia(() => false);
    const { result } = renderHook(() => useMediaQuery(NARROW_SCREEN_QUERY));
    expect(result.current).toBe(false);
    expect(state.listenerCount(NARROW_SCREEN_QUERY)).toBe(1);
    act(() => state.setMatches(NARROW_SCREEN_QUERY, true));
    expect(result.current).toBe(true);
    act(() => state.setMatches(NARROW_SCREEN_QUERY, false));
    expect(result.current).toBe(false);
  });

  it('re-subscribes when the query changes and drops the old listener', () => {
    const state = installMatchMedia((query) => query === COARSE);
    const { result, rerender } = renderHook(({ query }) => useMediaQuery(query), {
      initialProps: { query: NARROW_SCREEN_QUERY },
    });
    expect(result.current).toBe(false);
    expect(state.listenerCount(NARROW_SCREEN_QUERY)).toBe(1);
    rerender({ query: COARSE });
    expect(result.current).toBe(true);
    expect(state.listenerCount(COARSE)).toBe(1);
    expect(state.listenerCount(NARROW_SCREEN_QUERY)).toBe(0);
  });

  it('removes its change listener on unmount', () => {
    const state = installMatchMedia(() => true);
    const { unmount } = renderHook(() => useMediaQuery(NARROW_SCREEN_QUERY));
    expect(state.listenerCount(NARROW_SCREEN_QUERY)).toBe(1);
    unmount();
    expect(state.listenerCount(NARROW_SCREEN_QUERY)).toBe(0);
  });

  it('falls back to false when window.matchMedia is unavailable', () => {
    const original = window.matchMedia;
    window.matchMedia = undefined;
    try {
      const { result } = renderHook(() => useMediaQuery(NARROW_SCREEN_QUERY));
      expect(result.current).toBe(false);
    } finally {
      window.matchMedia = original;
    }
  });

  it('treats a throwing matchMedia as no match', () => {
    installMatchMedia(() => true);
    window.matchMedia.mockImplementation(() => { throw new SyntaxError('bad query'); });
    const { result } = renderHook(() => useMediaQuery(NARROW_SCREEN_QUERY));
    expect(result.current).toBe(false);
  });
});

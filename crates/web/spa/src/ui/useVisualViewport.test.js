// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, waitFor } from '@testing-library/react';
import { createElement, useRef } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  computeViewportMetrics,
  isNearBottom,
  shouldDismissKeyboardOnSwipe,
  useTranscriptKeyboardLink,
  useVisualViewport,
} from './useVisualViewport.js';

function createFakeVisualViewport({ width = 390, height = 844, offsetTop = 0 } = {}) {
  const listeners = { resize: new Set(), scroll: new Set() };
  const vv = {
    width,
    height,
    offsetTop,
    addEventListener: (ev, fn) => listeners[ev]?.add(fn),
    removeEventListener: (ev, fn) => listeners[ev]?.delete(fn),
    emit(ev, patch = {}) {
      Object.assign(vv, patch);
      for (const fn of listeners[ev] || []) fn();
    },
  };
  return vv;
}

function Harness({ enabled = true, onMetrics }) {
  const viewport = useVisualViewport({ enabled });
  const scrollRef = useRef(null);
  const kbLink = useTranscriptKeyboardLink({ enabled, viewport, scrollRef });
  onMetrics?.(viewport);
  return createElement(
    'div',
    null,
    createElement(
      'div',
      {
        ref: scrollRef,
        'data-testid': 'transcript',
        onScroll: kbLink.onTranscriptScroll,
        onTouchStart: kbLink.onTranscriptTouchStart,
        onTouchEnd: kbLink.onTranscriptTouchEnd,
        onClick: kbLink.onTranscriptClick,
      },
      createElement('p', { 'data-testid': 'blank' }, '消息文本'),
      createElement('button', { type: 'button', 'data-testid': 'btn' }, '操作'),
    ),
    createElement('textarea', { 'data-testid': 'composer' }),
  );
}

const origVV = window.visualViewport;
const origInnerHeight = window.innerHeight;
const origRAF = window.requestAnimationFrame;
const origCancelRAF = window.cancelAnimationFrame;

beforeEach(() => {
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 844 });
  window.requestAnimationFrame = (cb) => {
    cb(0);
    return 1;
  };
  window.cancelAnimationFrame = vi.fn();
  document.documentElement.style.removeProperty('--oc-vvh');
  document.documentElement.style.removeProperty('--oc-vv-offset-top');
  document.documentElement.classList.remove('oc-keyboard-open');
});

afterEach(() => {
  cleanup();
  Object.defineProperty(window, 'visualViewport', { configurable: true, writable: true, value: origVV });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: origInnerHeight });
  window.requestAnimationFrame = origRAF;
  window.cancelAnimationFrame = origCancelRAF;
  document.documentElement.style.removeProperty('--oc-vvh');
  document.documentElement.style.removeProperty('--oc-vv-offset-top');
  document.documentElement.classList.remove('oc-keyboard-open');
});

describe('useVisualViewport pure helpers', () => {
  it('computes viewport height, offsetTop, and keyboard state with graceful fallback', () => {
    expect(computeViewportMetrics(null, 844, 844)).toEqual({
      height: null,
      offsetTop: 0,
      keyboardOpen: false,
      keyboardHeight: 0,
    });
    expect(computeViewportMetrics({ height: 844, offsetTop: 0 }, 844, 844)).toEqual({
      height: 844,
      offsetTop: 0,
      keyboardOpen: false,
      keyboardHeight: 0,
    });
    expect(computeViewportMetrics({ height: 460, offsetTop: 12 }, 844, 844)).toEqual({
      height: 460,
      offsetTop: 12,
      keyboardOpen: true,
      keyboardHeight: 384,
    });
  });

  it('detects near-bottom scroll and downward keyboard dismiss swipe', () => {
    expect(isNearBottom({ scrollHeight: 1000, scrollTop: 550, clientHeight: 400 })).toBe(true);
    expect(isNearBottom({ scrollHeight: 1000, scrollTop: 300, clientHeight: 400 })).toBe(false);
    expect(shouldDismissKeyboardOnSwipe({ deltaY: 60, deltaX: 10 })).toBe(true);
    expect(shouldDismissKeyboardOnSwipe({ deltaY: 30, deltaX: 5 })).toBe(false);
    expect(shouldDismissKeyboardOnSwipe({ deltaY: 60, deltaX: 55 })).toBe(false);
  });
});

describe('useVisualViewport & useTranscriptKeyboardLink DOM behavior', () => {
  it('writes --oc-vvh/--oc-vv-offset-top, toggles oc-keyboard-open, and cleans up on unmount', () => {
    const vv = createFakeVisualViewport({ width: 390, height: 844, offsetTop: 0 });
    Object.defineProperty(window, 'visualViewport', { configurable: true, writable: true, value: vv });
    let latest;
    const { unmount } = render(createElement(Harness, { enabled: true, onMetrics: (m) => { latest = m; } }));

    expect(document.documentElement.style.getPropertyValue('--oc-vvh')).toBe('844px');
    expect(document.documentElement.classList.contains('oc-keyboard-open')).toBe(false);
    expect(latest.keyboardOpen).toBe(false);

    // Simulate iOS/Android soft keyboard opening (844 -> 460 with 10px offsetTop)
    act(() => { vv.emit('resize', { height: 460, offsetTop: 10 }); });
    expect(document.documentElement.style.getPropertyValue('--oc-vvh')).toBe('460px');
    expect(document.documentElement.style.getPropertyValue('--oc-vv-offset-top')).toBe('10px');
    expect(document.documentElement.classList.contains('oc-keyboard-open')).toBe(true);
    expect(latest.keyboardOpen).toBe(true);

    // Simulate keyboard closing back to full height
    act(() => { vv.emit('resize', { height: 844, offsetTop: 0 }); });
    expect(document.documentElement.style.getPropertyValue('--oc-vvh')).toBe('844px');
    expect(document.documentElement.classList.contains('oc-keyboard-open')).toBe(false);

    unmount();
    expect(document.documentElement.style.getPropertyValue('--oc-vvh')).toBe('');
    expect(document.documentElement.classList.contains('oc-keyboard-open')).toBe(false);
  });

  it('degrades cleanly without visualViewport (CSS 100dvh fallback)', () => {
    Object.defineProperty(window, 'visualViewport', { configurable: true, writable: true, value: undefined });
    let latest;
    render(createElement(Harness, { enabled: true, onMetrics: (m) => { latest = m; } }));
    expect(document.documentElement.style.getPropertyValue('--oc-vvh')).toBe('');
    expect(latest).toEqual({ height: null, offsetTop: 0, keyboardOpen: false, keyboardHeight: 0 });
  });

  it('auto-scrolls transcript only when near bottom and dismisses keyboard on blank tap or downward swipe', async () => {
    const vv = createFakeVisualViewport({ width: 390, height: 844, offsetTop: 0 });
    Object.defineProperty(window, 'visualViewport', { configurable: true, writable: true, value: vv });
    const { getByTestId } = render(createElement(Harness, { enabled: true }));

    const transcript = getByTestId('transcript');
    const composer = getByTestId('composer');
    const scrollToSpy = vi.fn();
    transcript.scrollTo = scrollToSpy;
    Object.defineProperty(transcript, 'scrollHeight', { configurable: true, value: 1200 });
    Object.defineProperty(transcript, 'clientHeight', { configurable: true, value: 400 });
    Object.defineProperty(transcript, 'scrollTop', { configurable: true, writable: true, value: 780 });

    // User is near bottom -> keyboard opens -> smooth scroll to bottom
    fireEvent.scroll(transcript);
    act(() => { vv.emit('resize', { height: 460, offsetTop: 0 }); });
    await waitFor(() => expect(scrollToSpy).toHaveBeenCalledWith({ top: 1200, behavior: 'smooth' }));

    // Interactive button click inside transcript must NOT blur focused composer
    composer.focus();
    expect(document.activeElement).toBe(composer);
    fireEvent.click(getByTestId('btn'));
    expect(document.activeElement).toBe(composer);

    // Blank transcript tap blurs composer
    fireEvent.click(getByTestId('blank'));
    expect(document.activeElement).not.toBe(composer);

    // Downward swipe on transcript also blurs composer
    composer.focus();
    expect(document.activeElement).toBe(composer);
    fireEvent.touchStart(transcript, { touches: [{ clientX: 100, clientY: 120 }] });
    fireEvent.touchEnd(transcript, { changedTouches: [{ clientX: 105, clientY: 200 }] });
    expect(document.activeElement).not.toBe(composer);

    // When scrolled far up in history, reopening keyboard must NOT yank scroll to bottom
    scrollToSpy.mockClear();
    act(() => { vv.emit('resize', { height: 844, offsetTop: 0 }); });
    transcript.scrollTop = 100;
    fireEvent.scroll(transcript);
    act(() => { vv.emit('resize', { height: 460, offsetTop: 0 }); });
    expect(scrollToSpy).not.toHaveBeenCalled();
  });
});

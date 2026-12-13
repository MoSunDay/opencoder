// @vitest-environment jsdom
import '../test/setup-dom.js';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  computeScrollSignature,
  distanceFromBottom,
  nextScrollStateOnScroll,
  useAutoStickScroll,
} from './useAutoStickScroll.js';
import { ScrollToBottomFab } from './transcriptStage.jsx';

function ScrollHarness({ turns, pendingSay = '', resetKey = 's1', onState }) {
  const scrollRef = useRef(null);
  const stick = useAutoStickScroll({ scrollRef, turns, pendingSay, resetKey });
  onState?.(stick);
  return (
    <div>
      <div ref={scrollRef} data-testid="scroller" onScroll={stick.onScroll} />
      <ScrollToBottomFab
        visible={stick.showFab}
        hasUnread={stick.hasUnreadBelow}
        onClick={() => stick.scrollToBottom({ smooth: true })}
      />
    </div>
  );
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('useAutoStickScroll pure helpers', () => {
  it('computes distance, unlock/relock transitions, and content signatures cleanly', () => {
    expect(distanceFromBottom({ scrollHeight: 1000, scrollTop: 500, clientHeight: 400 })).toBe(100);
    expect(nextScrollStateOnScroll({ locked: true, showFab: false, hasUnreadBelow: false }, 120))
      .toEqual({ locked: false, showFab: true, hasUnreadBelow: false });
    expect(nextScrollStateOnScroll({ locked: false, showFab: true, hasUnreadBelow: true }, 40))
      .toEqual({ locked: true, showFab: false, hasUnreadBelow: false });
    expect(computeScrollSignature([], 'a')).not.toBe(computeScrollSignature([], 'ab'));
  });

  it('tracks thinking and tool output deltas plus open-to-sealed Markdown transitions in scroll signature', () => {
    const t1 = [{ kind: 'steps', progressActive: true, steps: [{ think: 'a', calls: [{ id: 'c1', output: '' }] }] }];
    const t2 = [{ kind: 'steps', progressActive: true, steps: [{ think: 'ab', calls: [{ id: 'c1', output: '' }] }] }];
    const t3 = [{ kind: 'steps', progressActive: true, steps: [{ think: 'ab', calls: [{ id: 'c1', output: 'ok' }] }] }];
    expect(computeScrollSignature(t1, '')).not.toBe(computeScrollSignature(t2, ''));
    expect(computeScrollSignature(t2, '')).not.toBe(computeScrollSignature(t3, ''));
    const openTurn = [{ kind: 'text', role: 'assistant', text: '**hi**', open: true }];
    const sealedTurn = [{ kind: 'text', role: 'assistant', text: '**hi**', open: false }];
    expect(computeScrollSignature(openTurn, '')).not.toBe(computeScrollSignature(sealedTurn, ''));
  });
});

describe('useAutoStickScroll & ScrollToBottomFab DOM behavior', () => {
  it('auto-sticks while locked, yields to scroll-up with unread badge on streaming frames, and restores on FAB click', () => {
    let latest;
    const { getByTestId, rerender } = render(
      <ScrollHarness turns={[{ kind: 'text', role: 'user', text: 'hi' }]} pendingSay="" onState={(s) => { latest = s; }} />,
    );
    const scroller = getByTestId('scroller');
    let scrollTop = 600;
    const scrollToSpy = vi.fn(({ top }) => { scrollTop = top; });
    scroller.scrollTo = scrollToSpy;
    Object.defineProperty(scroller, 'scrollHeight', { configurable: true, writable: true, value: 1000 });
    Object.defineProperty(scroller, 'clientHeight', { configurable: true, value: 400 });
    Object.defineProperty(scroller, 'scrollTop', {
      configurable: true,
      get: () => scrollTop,
      set: (v) => { scrollTop = v; },
    });

    // While locked at bottom: new streaming chunk keeps sticking without showing FAB.
    scroller.scrollHeight = 1150;
    rerender(
      <ScrollHarness turns={[{ kind: 'text', role: 'user', text: 'hi' }]} pendingSay="流式输出中" onState={(s) => { latest = s; }} />,
    );
    expect(scrollTop).toBe(1150);
    expect(screen.queryByRole('button', { name: /回到底部/ })).toBeNull();

    // User scrolls up (>96px away from bottom) -> unlocks, shows「回到底部」FAB.
    scrollTop = 200;
    fireEvent.scroll(scroller);
    expect(latest.locked).toBe(false);
    expect(screen.getByRole('button', { name: '回到底部' })).toBeTruthy();

    // New streaming output arrives while unlocked -> MUST NOT yank scrollTop; marks unread「新消息」FAB!
    scroller.scrollHeight = 1400;
    rerender(
      <ScrollHarness turns={[{ kind: 'text', role: 'user', text: 'hi' }]} pendingSay="流式输出中…更多内容" onState={(s) => { latest = s; }} />,
    );
    expect(scrollTop).toBe(200);
    const unreadFab = screen.getByRole('button', { name: '有新消息，回到底部' });
    expect(unreadFab.textContent).toContain('新消息');
    expect(unreadFab.querySelector('.oc-scroll-fab-dot')).toBeTruthy();

    // Clicking FAB smoothly scrolls to bottom, clears unread & hides FAB, restoring lock.
    fireEvent.click(unreadFab);
    expect(scrollToSpy).toHaveBeenCalledWith({ top: 1400, behavior: 'smooth' });
    expect(latest.locked).toBe(true);
    expect(latest.hasUnreadBelow).toBe(false);
    expect(screen.queryByRole('button', { name: /回到底部/ })).toBeNull();
  });

  it('restores lock when user manually scrolls back near bottom and resets on dialog change', () => {
    let latest;
    const { getByTestId, rerender } = render(
      <ScrollHarness turns={[{ kind: 'text', role: 'user', text: 'hi' }]} resetKey="s1" onState={(s) => { latest = s; }} />,
    );
    const scroller = getByTestId('scroller');
    let scrollTop = 100;
    Object.defineProperty(scroller, 'scrollHeight', { configurable: true, value: 1000 });
    Object.defineProperty(scroller, 'clientHeight', { configurable: true, value: 400 });
    Object.defineProperty(scroller, 'scrollTop', {
      configurable: true,
      get: () => scrollTop,
      set: (v) => { scrollTop = v; },
    });

    fireEvent.scroll(scroller);
    expect(latest.showFab).toBe(true);

    // Manually scroll back within <=96px of bottom -> re-locks & hides FAB.
    scrollTop = 540;
    fireEvent.scroll(scroller);
    expect(latest.locked).toBe(true);
    expect(latest.showFab).toBe(false);

    // Scroll up again, then switch dialog resetKey -> clean reset.
    scrollTop = 100;
    fireEvent.scroll(scroller);
    expect(latest.showFab).toBe(true);
    rerender(
      <ScrollHarness turns={[]} resetKey="s2" onState={(s) => { latest = s; }} />,
    );
    expect(latest.locked).toBe(true);
    expect(latest.showFab).toBe(false);
  });

  it('stays locked and re-pins when scrollHeight grows below viewport without upward user scroll', () => {
    let latest;
    const { getByTestId, rerender } = render(
      <ScrollHarness turns={[{ kind: 'text', role: 'user', text: 'hi' }]} pendingSay="" onState={(s) => { latest = s; }} />,
    );
    const scroller = getByTestId('scroller');
    let scrollTop = 600;
    Object.defineProperty(scroller, 'scrollHeight', { configurable: true, writable: true, value: 1000 });
    Object.defineProperty(scroller, 'clientHeight', { configurable: true, value: 400 });
    Object.defineProperty(scroller, 'scrollTop', {
      configurable: true,
      get: () => scrollTop,
      set: (v) => { scrollTop = Math.min(v, Math.max(0, scroller.scrollHeight - scroller.clientHeight)); },
    });

    // Establish baseline height while locked (browser clamps scrollTop to scrollHeight - clientHeight = 600).
    rerender(
      <ScrollHarness turns={[{ kind: 'text', role: 'user', text: 'hi' }]} pendingSay="a" onState={(s) => { latest = s; }} />,
    );
    expect(scrollTop).toBe(600);

    // Content grows rapidly (e.g. code block expands -> dist=400>96) and a scroll event fires before next render.
    scroller.scrollHeight = 1400;
    fireEvent.scroll(scroller);
    expect(latest.locked).toBe(true);
    expect(scrollTop).toBe(1000);
    expect(latest.showFab).toBe(false);
  });
});

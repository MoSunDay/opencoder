// chat/useAutoStickScroll.js — 对齐 TUI follow 语义的自动跟随滚动管理（纯函数 + Hook，无 class）。
//
// 行为对齐 crates/tui/src/render_viewport.rs：
//   - 默认 follow=true：任何流式输出（thinking、tool 调用/输出、subagent、pendingSay、
//     Markdown 定稿重排、图片加载导致的内容增高）都实时紧贴跟随至最新输出；
//   - 仅当用户主动向上滚动离开底部区间（>96px）时解除跟随并展示「↓ 回到底部 / 新消息」按钮，
//     绝不因为内容变高或异步 scroll 事件误解除跟随；
//   - 滑回底部、点击按钮、发送新任务或切换会话时立即重新锁定跟随。
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

export const STICK_THRESHOLD_PX = 96;

export function distanceFromBottom(el) {
  if (!el) return 0;
  return Math.max(0, (el.scrollHeight || 0) - (el.scrollTop || 0) - (el.clientHeight || 0));
}

function stepSignature(turn) {
  const steps = Array.isArray(turn.steps) ? turn.steps : [];
  const lastStep = steps.length ? steps[steps.length - 1] : null;
  const thinkText = lastStep && (typeof lastStep.thinking === 'string' ? lastStep.thinking : (typeof lastStep.think === 'string' ? lastStep.think : ''));
  const thinkLen = thinkText.length;
  const calls = lastStep && Array.isArray(lastStep.calls) ? lastStep.calls : [];
  let callDigest = 0;
  for (let i = 0; i < calls.length; i += 1) {
    const c = calls[i];
    if (!c) continue;
    const outLen = typeof c.output === 'string' ? c.output.length : 0;
    const inLen = typeof c.input === 'string' ? c.input.length : (c.input ? 1 : 0);
    callDigest += outLen + inLen + (c.durationMs != null ? 1 : 0) + (c.isError ? 2 : 0);
  }
  return `${steps.length}:${thinkLen}:${calls.length}:${callDigest}:${turn.progressActive ? 1 : 0}:${turn.sayStreaming ? 1 : 0}`;
}

export function computeScrollSignature(turns, pendingSay, status = '') {
  const list = Array.isArray(turns) ? turns : [];
  const last = list.length ? list[list.length - 1] : null;
  const lastTextLen = last && typeof last.text === 'string' ? last.text.length : 0;
  const lastStepsSig = last && last.kind === 'steps' ? stepSignature(last) : '0';
  const lastCallsLen = last && Array.isArray(last.calls) ? last.calls.length : 0;
  const lastEventsLen = last && Array.isArray(last.events) ? last.events.length : 0;
  const lastSubSayLen = last && typeof last.pendingSay === 'string' ? last.pendingSay.length : 0;
  const lastOpen = last && last.open === true ? 1 : 0;
  const sayLen = typeof pendingSay === 'string' ? pendingSay.length : 0;
  return `${list.length}:${last ? last.kind : ''}:${lastOpen}:${lastTextLen}:${lastStepsSig}:${lastCallsLen}:${lastEventsLen}:${lastSubSayLen}:${sayLen}:${status || ''}`;
}

export function nextScrollStateOnScroll(prev, distancePx, threshold = STICK_THRESHOLD_PX) {
  if (distancePx > threshold) {
    return {
      locked: false,
      showFab: true,
      hasUnreadBelow: Boolean(prev && prev.hasUnreadBelow),
    };
  }
  return {
    locked: true,
    showFab: false,
    hasUnreadBelow: false,
  };
}

export function useAutoStickScroll({ scrollRef, contentRef, turns, pendingSay = '', status = '', resetKey = '' }) {
  const [state, setState] = useState({ locked: true, showFab: false, hasUnreadBelow: false });
  const lockedRef = useRef(true);
  const sigRef = useRef('');
  const smoothScrollingRef = useRef(false);
  const lastScrollTopRef = useRef(null);
  const lastScrollHeightRef = useRef(0);
  const rafRef = useRef(0);

  const signature = computeScrollSignature(turns, pendingSay, status);

  const pinToBottom = useCallback((immediate = true) => {
    const el = scrollRef.current;
    if (!el) return;
    const applyScroll = (node) => {
      node.scrollTop = node.scrollHeight;
      lastScrollTopRef.current = node.scrollTop;
      lastScrollHeightRef.current = node.scrollHeight || 0;
    };
    const hasRaf = typeof window !== 'undefined' && typeof window.requestAnimationFrame === 'function';
    if (immediate || !hasRaf) {
      if (rafRef.current && hasRaf) {
        window.cancelAnimationFrame(rafRef.current);
        rafRef.current = 0;
      }
      applyScroll(el);
      return;
    }
    if (rafRef.current) return;
    rafRef.current = window.requestAnimationFrame(() => {
      rafRef.current = 0;
      const cur = scrollRef.current;
      if (cur && lockedRef.current) {
        applyScroll(cur);
      }
    });
  }, [scrollRef]);

  useEffect(() => () => {
    if (rafRef.current && typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
      window.cancelAnimationFrame(rafRef.current);
    }
  }, []);

  // Reset follow lock when switching conversations or nodes.
  useEffect(() => {
    lockedRef.current = true;
    smoothScrollingRef.current = false;
    lastScrollTopRef.current = null;
    lastScrollHeightRef.current = 0;
    sigRef.current = signature;
    setState({ locked: true, showFab: false, hasUnreadBelow: false });
    pinToBottom(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [resetKey]);

  // Follow any new turns, thinking/tool deltas, pendingSay chunks, or sealed Markdown transitions.
  useEffect(() => {
    if (!sigRef.current) {
      sigRef.current = signature;
      return;
    }
    if (sigRef.current === signature) return;
    sigRef.current = signature;

    if (lockedRef.current) {
      pinToBottom();
      return;
    }
    setState((prev) => (prev.hasUnreadBelow && prev.showFab ? prev : {
      ...prev,
      showFab: true,
      hasUnreadBelow: true,
    }));
  }, [signature, pinToBottom]);

  // Keep pinned to bottom when inner content height changes (Markdown render, code blocks, images, TurnLiveRegion growth).
  useEffect(() => {
    const inner = contentRef && contentRef.current;
    if (!inner || typeof ResizeObserver === 'undefined') return undefined;
    const ro = new ResizeObserver(() => {
      if (lockedRef.current) {
        pinToBottom(false);
      }
    });
    ro.observe(inner);
    return () => ro.disconnect();
  }, [contentRef, pinToBottom, resetKey]);

  const onScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const prevTop = lastScrollTopRef.current;
    const prevHeight = lastScrollHeightRef.current;
    const curTop = el.scrollTop || 0;
    const curHeight = el.scrollHeight || 0;
    lastScrollTopRef.current = curTop;
    lastScrollHeightRef.current = curHeight;

    const dist = distanceFromBottom(el);

    // During smooth scroll-to-bottom animation: keep locked while gliding downward,
    // clear immediately on arrival or if the user interrupts by scrolling upward.
    if (smoothScrollingRef.current) {
      if (dist <= STICK_THRESHOLD_PX) {
        smoothScrollingRef.current = false;
        return;
      }
      if (prevTop === null || curTop >= prevTop - 2) {
        return;
      }
      smoothScrollingRef.current = false;
    }

    // Content growing below the viewport while follow is locked must never falsely unlock.
    const grewWithoutScrollUp = (
      lockedRef.current
      && dist > STICK_THRESHOLD_PX
      && prevHeight > 0
      && curHeight > prevHeight
      && prevTop !== null
      && curTop >= prevTop - 2
    );
    if (grewWithoutScrollUp) {
      pinToBottom();
      return;
    }

    setState((prev) => {
      const next = nextScrollStateOnScroll(prev, dist);
      lockedRef.current = next.locked;
      if (prev.locked === next.locked && prev.showFab === next.showFab && prev.hasUnreadBelow === next.hasUnreadBelow) {
        return prev;
      }
      return next;
    });
  }, [scrollRef, pinToBottom]);

  const scrollToBottom = useCallback(({ smooth = true } = {}) => {
    const el = scrollRef.current;
    lockedRef.current = true;
    setState({ locked: true, showFab: false, hasUnreadBelow: false });
    if (!el) return;
    lastScrollHeightRef.current = el.scrollHeight || 0;
    if (smooth && typeof el.scrollTo === 'function') {
      smoothScrollingRef.current = true;
      try {
        el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
      } catch {
        smoothScrollingRef.current = false;
        el.scrollTop = el.scrollHeight;
      }
    } else {
      smoothScrollingRef.current = false;
      el.scrollTop = el.scrollHeight;
    }
    lastScrollTopRef.current = el.scrollTop;
    if (distanceFromBottom(el) <= STICK_THRESHOLD_PX) {
      smoothScrollingRef.current = false;
    }
  }, [scrollRef]);

  return useMemo(() => ({
    locked: state.locked,
    showFab: state.showFab,
    hasUnreadBelow: state.hasUnreadBelow,
    onScroll,
    scrollToBottom,
  }), [state.locked, state.showFab, state.hasUnreadBelow, onScroll, scrollToBottom]);
}

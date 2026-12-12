// chat/useAutoStickScroll.js — 转录区智能滚动锁定与未读新消息状态管理（纯函数 + Hook，无 class）。
//
// 识别用户主动上滑离开底部区间（>96px）即解除跟随锁定，绝不抢手指滚动；
// 锁定解除期间若抵达新流式 pendingSay 或新 Turn/Step，标记 hasUnreadBelow；
// 用户滑回底部或点击「↓ 回到底部 / 新消息」FAB 后平滑滚底并恢复锁定。
import { useCallback, useEffect, useRef, useState } from 'react';

export const STICK_THRESHOLD_PX = 96;

export function distanceFromBottom(el) {
  if (!el) return 0;
  return Math.max(0, (el.scrollHeight || 0) - (el.scrollTop || 0) - (el.clientHeight || 0));
}

export function computeScrollSignature(turns, pendingSay) {
  const list = Array.isArray(turns) ? turns : [];
  const last = list.length ? list[list.length - 1] : null;
  const lastTextLen = last && typeof last.text === 'string' ? last.text.length : 0;
  const lastStepsLen = last && Array.isArray(last.steps) ? last.steps.length : 0;
  const lastCallsLen = last && Array.isArray(last.calls) ? last.calls.length : 0;
  const lastEventsLen = last && Array.isArray(last.events) ? last.events.length : 0;
  const sayLen = typeof pendingSay === 'string' ? pendingSay.length : 0;
  return `${list.length}:${last ? last.kind : ''}:${lastTextLen}:${lastStepsLen}:${lastCallsLen}:${lastEventsLen}:${sayLen}`;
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

export function useAutoStickScroll({ scrollRef, turns, pendingSay = '', resetKey = '' }) {
  const [state, setState] = useState({ locked: true, showFab: false, hasUnreadBelow: false });
  const lockedRef = useRef(true);
  const sigRef = useRef('');
  const programmaticScrollRef = useRef(false);

  const signature = computeScrollSignature(turns, pendingSay);

  // Reset lock & unread flags when switching conversations or nodes.
  useEffect(() => {
    lockedRef.current = true;
    sigRef.current = signature;
    setState({ locked: true, showFab: false, hasUnreadBelow: false });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [resetKey]);

  // React to new streaming content or turns arriving.
  useEffect(() => {
    if (!sigRef.current) {
      sigRef.current = signature;
      return;
    }
    if (sigRef.current === signature) return;
    sigRef.current = signature;

    const el = scrollRef.current;
    if (lockedRef.current) {
      if (el) {
        programmaticScrollRef.current = true;
        el.scrollTop = el.scrollHeight;
        programmaticScrollRef.current = false;
      }
      return;
    }
    setState((prev) => (prev.hasUnreadBelow && prev.showFab ? prev : {
      ...prev,
      showFab: true,
      hasUnreadBelow: true,
    }));
  }, [signature, scrollRef]);

  const onScroll = useCallback(() => {
    if (programmaticScrollRef.current) return;
    const el = scrollRef.current;
    if (!el) return;
    const dist = distanceFromBottom(el);
    setState((prev) => {
      const next = nextScrollStateOnScroll(prev, dist);
      lockedRef.current = next.locked;
      if (prev.locked === next.locked && prev.showFab === next.showFab && prev.hasUnreadBelow === next.hasUnreadBelow) {
        return prev;
      }
      return next;
    });
  }, [scrollRef]);

  const scrollToBottom = useCallback(({ smooth = true } = {}) => {
    const el = scrollRef.current;
    lockedRef.current = true;
    setState({ locked: true, showFab: false, hasUnreadBelow: false });
    if (!el) return;
    programmaticScrollRef.current = true;
    if (smooth && typeof el.scrollTo === 'function') {
      try {
        el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
      } catch {
        el.scrollTop = el.scrollHeight;
      }
    } else {
      el.scrollTop = el.scrollHeight;
    }
    if (typeof window !== 'undefined' && typeof window.requestAnimationFrame === 'function') {
      window.requestAnimationFrame(() => { programmaticScrollRef.current = false; });
    } else {
      programmaticScrollRef.current = false;
    }
  }, [scrollRef]);

  return {
    locked: state.locked,
    showFab: state.showFab,
    hasUnreadBelow: state.hasUnreadBelow,
    onScroll,
    scrollToBottom,
  };
}

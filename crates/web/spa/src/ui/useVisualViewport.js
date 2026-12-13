// ui/useVisualViewport.js — VisualViewport 软键盘联动与移动端动态高度 Hook（纯函数，无 class）。
//
// 监听 window.visualViewport 的 resize / scroll，通过 rAF 节流向根节点写入
// `--oc-vvh`、`--oc-vv-offset-top` 与 `html.oc-keyboard-open` 类；
// 不支持 visualViewport 的环境自动降级为 CSS `100dvh`（零报错）。
import { useEffect, useMemo, useRef, useState } from 'react';

export const KEYBOARD_OPEN_THRESHOLD_PX = 120;
export const NEAR_BOTTOM_THRESHOLD_PX = 96;
export const SWIPE_DISMISS_DELTA_PX = 48;

const EMPTY_METRICS = Object.freeze({
  height: null,
  offsetTop: 0,
  keyboardOpen: false,
  keyboardHeight: 0,
});

/// Pure viewport metrics calculation (works across iOS Safari & Android Chrome).
export function computeViewportMetrics(vv, innerHeight = 0, baselineHeight = 0) {
  if (!vv || typeof vv.height !== 'number' || !Number.isFinite(vv.height) || vv.height <= 0) {
    return EMPTY_METRICS;
  }
  const height = Math.max(0, Math.round(vv.height));
  const offsetTop = Math.max(0, Math.round(typeof vv.offsetTop === 'number' && Number.isFinite(vv.offsetTop) ? vv.offsetTop : 0));
  const refHeight = Math.max(
    Math.round(Number.isFinite(baselineHeight) ? baselineHeight : 0),
    Math.round(Number.isFinite(innerHeight) ? innerHeight : 0),
    height,
  );
  const delta = Math.max(0, refHeight - height);
  const keyboardOpen = delta >= KEYBOARD_OPEN_THRESHOLD_PX;
  const keyboardHeight = keyboardOpen ? delta : 0;
  return { height, offsetTop, keyboardOpen, keyboardHeight };
}

/// True when a scroll container is currently within `thresholdPx` of its bottom edge.
export function isNearBottom(el, thresholdPx = NEAR_BOTTOM_THRESHOLD_PX) {
  if (!el) return true;
  const remaining = (el.scrollHeight || 0) - (el.scrollTop || 0) - (el.clientHeight || 0);
  return remaining <= thresholdPx;
}

/// True when a downward touch gesture on the transcript should collapse the soft keyboard.
export function shouldDismissKeyboardOnSwipe({ deltaY = 0, deltaX = 0 }) {
  return deltaY >= SWIPE_DISMISS_DELTA_PX && Math.abs(deltaY) > Math.abs(deltaX) * 1.5;
}

let activeRootBinders = 0;

function applyRootVars(el, metrics) {
  if (!el || !el.style) return;
  if (metrics.height !== null) {
    el.style.setProperty('--oc-vvh', `${metrics.height}px`);
    el.style.setProperty('--oc-vv-offset-top', `${metrics.offsetTop}px`);
  } else {
    el.style.removeProperty('--oc-vvh');
    el.style.removeProperty('--oc-vv-offset-top');
  }
  el.classList?.toggle('oc-keyboard-open', Boolean(metrics.keyboardOpen));
}

function clearRootVars(el) {
  if (!el || !el.style) return;
  el.style.removeProperty('--oc-vvh');
  el.style.removeProperty('--oc-vv-offset-top');
  el.classList?.remove('oc-keyboard-open');
}

/// Subscribe to `window.visualViewport` on narrow screens, throttling updates via rAF.
export function useVisualViewport({ enabled = true } = {}) {
  const [metrics, setMetrics] = useState(EMPTY_METRICS);
  const baselineRef = useRef({ width: 0, height: 0 });

  useEffect(() => {
    if (!enabled || typeof window === 'undefined') {
      setMetrics(EMPTY_METRICS);
      return undefined;
    }
    const vv = window.visualViewport;
    const rootEl = document.documentElement;
    if (!vv) {
      setMetrics(EMPTY_METRICS);
      return undefined;
    }

    activeRootBinders += 1;
    let scheduled = false;
    let rafId = null;

    const readAndCommit = () => {
      scheduled = false;
      rafId = null;
      const curWidth = Math.round(vv.width || window.innerWidth || 0);
      const curHeight = Math.round(vv.height || 0);
      const innerH = Math.round(window.innerHeight || 0);
      // Reset baseline when orientation/width changes significantly (portrait <-> landscape).
      if (Math.abs(curWidth - baselineRef.current.width) > 40 || baselineRef.current.height === 0) {
        baselineRef.current = { width: curWidth, height: Math.max(curHeight, innerH) };
      } else {
        baselineRef.current.height = Math.max(baselineRef.current.height, curHeight, innerH);
      }
      const next = computeViewportMetrics(vv, innerH, baselineRef.current.height);
      applyRootVars(rootEl, next);
      setMetrics((prev) => (
        prev.height === next.height
        && prev.offsetTop === next.offsetTop
        && prev.keyboardOpen === next.keyboardOpen
          ? prev
          : next
      ));
    };

    const schedule = () => {
      if (scheduled) return;
      scheduled = true;
      if (typeof window.requestAnimationFrame === 'function') {
        const id = window.requestAnimationFrame(readAndCommit);
        if (scheduled) rafId = id;
      } else {
        readAndCommit();
      }
    };

    const onOrientationChange = () => {
      baselineRef.current = { width: 0, height: 0 };
      schedule();
    };

    readAndCommit();
    vv.addEventListener('resize', schedule);
    vv.addEventListener('scroll', schedule);
    window.addEventListener('orientationchange', onOrientationChange);

    return () => {
      if (rafId !== null && typeof window.cancelAnimationFrame === 'function') {
        window.cancelAnimationFrame(rafId);
      }
      vv.removeEventListener('resize', schedule);
      vv.removeEventListener('scroll', schedule);
      window.removeEventListener('orientationchange', onOrientationChange);
      activeRootBinders = Math.max(0, activeRootBinders - 1);
      if (activeRootBinders === 0) {
        clearRootVars(rootEl);
      }
    };
  }, [enabled]);

  return metrics;
}

/// Bind transcript auto-scroll on keyboard open + tap/swipe-down keyboard dismiss.
export function useTranscriptKeyboardLink({ enabled, viewport, scrollRef }) {
  const nearBottomRef = useRef(true);
  const touchStartRef = useRef(null);
  const prevOpenRef = useRef(false);

  const kbOpen = Boolean(viewport?.keyboardOpen);

  useEffect(() => {
    const isOpen = Boolean(enabled && kbOpen);
    const justOpened = isOpen && !prevOpenRef.current;
    prevOpenRef.current = isOpen;
    if (!isOpen || (!justOpened && !nearBottomRef.current)) return;
    if (!nearBottomRef.current) return;
    const el = scrollRef.current;
    if (!el) return;
    if (typeof el.scrollTo === 'function') {
      try {
        el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
      } catch {
        el.scrollTop = el.scrollHeight;
      }
    } else {
      el.scrollTop = el.scrollHeight;
    }
  }, [enabled, kbOpen, viewport?.height, scrollRef]);

  return useMemo(() => {
    const blurActiveComposer = () => {
      const active = typeof document !== 'undefined' ? document.activeElement : null;
      if (active && typeof active.blur === 'function' && (active.tagName === 'TEXTAREA' || active.tagName === 'INPUT')) {
        active.blur();
      }
    };
    return {
      onTranscriptScroll: () => {
        nearBottomRef.current = isNearBottom(scrollRef.current);
      },
      onTranscriptTouchStart: (e) => {
        if (!enabled || !kbOpen) return;
        const t = e.touches && e.touches[0];
        if (!t) return;
        touchStartRef.current = { x: t.clientX, y: t.clientY };
      },
      onTranscriptTouchEnd: (e) => {
        const start = touchStartRef.current;
        touchStartRef.current = null;
        if (!start || !enabled || !kbOpen) return;
        const t = e.changedTouches && e.changedTouches[0];
        if (!t) return;
        if (shouldDismissKeyboardOnSwipe({ deltaX: t.clientX - start.x, deltaY: t.clientY - start.y })) {
          blurActiveComposer();
        }
      },
      onTranscriptClick: (e) => {
        if (!enabled || !kbOpen) return;
        const sel = typeof window !== 'undefined' ? window.getSelection?.()?.toString() : '';
        if (sel) return;
        const target = e.target;
        if (target && typeof target.closest === 'function' && target.closest('button, a, input, textarea, [role="button"], pre, code, .ant-collapse-header')) {
          return;
        }
        blurActiveComposer();
      },
    };
  }, [enabled, kbOpen, scrollRef]);
}

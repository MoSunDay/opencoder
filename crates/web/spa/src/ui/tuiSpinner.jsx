// ui/tuiSpinner.jsx — 10-frame Braille spinner matching crates/tui/src/chat_types.rs::SPINNER (纯函数无 class).
// 共享单一 100ms 定时器，避免页面同时挂载多个 spinner 时产生多路定时器抖动。
import { memo, useSyncExternalStore } from 'react';

export const TUI_SPINNER_FRAMES = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

let frameIndex = 0;
let timerId = null;
const listeners = new Set();

function subscribe(listener) {
  listeners.add(listener);
  if (timerId === null) {
    timerId = setInterval(() => {
      frameIndex = (frameIndex + 1) % TUI_SPINNER_FRAMES.length;
      listeners.forEach((fn) => fn());
    }, 100);
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && timerId !== null) {
      clearInterval(timerId);
      timerId = null;
      frameIndex = 0;
    }
  };
}

function subscribeIdle() {
  return () => {};
}

function getSnapshot() {
  return frameIndex;
}

function getIdleSnapshot() {
  return 0;
}

export const TuiSpinner = memo(function TuiSpinner({ active = true, className = 'oc-tui-spinner' }) {
  const idx = useSyncExternalStore(
    active ? subscribe : subscribeIdle,
    active ? getSnapshot : getIdleSnapshot,
    getIdleSnapshot,
  );
  return (
    <span className={className} aria-hidden="true">
      {TUI_SPINNER_FRAMES[idx]}
    </span>
  );
});

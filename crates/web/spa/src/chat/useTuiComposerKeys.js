// chat/useTuiComposerKeys.js — TUI 模式键盘交互对齐（纯函数与 Hook，无 class）。
//
// 对齐 crates/tui/src/key_handler.rs：
//   - 命令浮层（/ $ @ #）：↑/↓ 切换高亮、Enter/Tab 确认、Esc 关闭；
//   - Ctrl+T：保留上下文在 act / plan 间切换（运行中拒绝并提示）；
//   - Shift+Tab：act → plan；plan 空闲时首按武装 5s /act_clear_context 倒计时，再按一次立即执行；
//   - 运行中双击 Esc（600ms 窗口）：硬中断当前执行，首按给出瞬态提示；
//   - 运行中或子代理活跃时：Enter 转向追加（桌面端）、Tab 排队；
//   - 历史提示词回溯：命令浮层关闭且光标位于首行/末行时 ↑/↓ 浏览已提交提示词。
import { useCallback, useEffect, useRef, useState } from 'react';
import { lastCommandToken } from '../commandMenu.js';
import { MODE_BUSY_FLASH, headRest } from './sessionGates.js';
import { warn } from '../notice.js';

export const ESC_CANCEL_WINDOW_MS = 600;
const ESC_HINT_MS = 1600;
const MAX_HISTORY = 50;

export function isCursorOnFirstLine(text, pos) {
  const s = String(text || '');
  const idx = typeof pos === 'number' ? Math.max(0, Math.min(pos, s.length)) : 0;
  return !s.slice(0, idx).includes('\n');
}

export function isCursorOnLastLine(text, pos) {
  const s = String(text || '');
  const idx = typeof pos === 'number' ? Math.max(0, Math.min(pos, s.length)) : s.length;
  return !s.slice(idx).includes('\n');
}

export function pushPromptHistory(history, prompt, limit = MAX_HISTORY) {
  const clean = String(prompt || '').trim();
  if (!clean) return history;
  if (history.length > 0 && history[history.length - 1] === clean) return history;
  const next = history.concat(clean);
  return next.length > limit ? next.slice(next.length - limit) : next;
}

export function stepPromptHistory(history, state, delta, currentInput) {
  if (!Array.isArray(history) || history.length === 0) return null;
  const { index, savedDraft } = state;
  if (delta > 0 && index === null) return null;
  const cur = index === null ? history.length : index;
  const next = Math.max(0, Math.min(history.length, cur + delta));
  if (next === cur) return null;
  if (next < history.length) {
    return {
      nextState: { index: next, savedDraft: index === null ? String(currentInput || '') : savedDraft },
      nextInput: history[next],
    };
  }
  return {
    nextState: { index: null, savedDraft: '' },
    nextInput: savedDraft,
  };
}

export function useTuiComposerKeys({
  input,
  setInput,
  hasImages,
  narrow,
  mobileInput,
  nodeReady,
  modeKind,
  sessionAgent,
  busy,
  liveSubagents,
  liveBg = 0,
  armedClear,
  isClearArmed,
  cancelArmClear,
  armClear,
  fireClearEarly,
  menuEntries,
  onPickCommand,
  onToggleActPlan,
  onSwitchToPlan,
  onQueue,
  onSteer,
  onInterrupt,
  onNotice,
  nowFn = () => Date.now(),
}) {
  const [menuIndex, setMenuIndex] = useState(0);
  const [menuDismissed, setMenuDismissed] = useState(false);
  const [escHint, setEscHint] = useState('');
  const menuNavigatedRef = useRef(false);
  const lastEscRef = useRef(0);
  const escTimerRef = useRef(null);
  const historyRef = useRef([]);
  const histStateRef = useRef({ index: null, savedDraft: '' });
  const prevInputRef = useRef(input);
  const latestInputRef = useRef(input);
  latestInputRef.current = input;
  const armedHandlersRef = useRef({ cancelArmClear, fireClearEarly, isClearArmed });
  armedHandlersRef.current = { cancelArmClear, fireClearEarly, isClearArmed };

  useEffect(() => {
    if (prevInputRef.current !== input) {
      prevInputRef.current = input;
      setMenuDismissed(false);
      setMenuIndex(0);
      menuNavigatedRef.current = false;
    }
  }, [input]);

  useEffect(() => {
    if (menuIndex >= menuEntries.length) {
      setMenuIndex(0);
    }
  }, [menuEntries.length, menuIndex]);

  const hasLiveBackground = liveSubagents > 0 || liveBg > 0;

  useEffect(() => {
    if (!busy && !hasLiveBackground) {
      lastEscRef.current = 0;
      setEscHint('');
    }
  }, [busy, hasLiveBackground]);

  useEffect(() => () => {
    if (escTimerRef.current) clearTimeout(escTimerRef.current);
  }, []);

  // Window-level fallback while the 5s clear-context countdown is armed:
  // even if focus moved outside the composer (e.g. PlanReviewDrawer or confirm bar),
  // a second Shift+Tab fires immediately and Esc cancels (TUI clear_confirm.rs::intercept parity).
  useEffect(() => {
    if (!armedClear || typeof window === 'undefined') return undefined;
    const onWindowKeyDown = (event) => {
      if (event.defaultPrevented || event.isComposing) return;
      const { cancelArmClear: cancelFn, fireClearEarly: fireFn, isClearArmed: checkArmed } = armedHandlersRef.current;
      if (checkArmed && !checkArmed()) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        cancelFn?.();
        return;
      }
      if (
        event.key === 'Tab'
        && event.shiftKey
        && !event.ctrlKey
        && !event.altKey
        && !event.metaKey
        && !event.repeat
      ) {
        event.preventDefault();
        fireFn?.(String(latestInputRef.current || '').trim());
      }
    };
    window.addEventListener('keydown', onWindowKeyDown);
    return () => window.removeEventListener('keydown', onWindowKeyDown);
  }, [armedClear]);

  const recordSubmitted = useCallback((prompt) => {
    historyRef.current = pushPromptHistory(historyRef.current, prompt);
    histStateRef.current = { index: null, savedDraft: '' };
  }, []);

  const resetHistoryCursor = useCallback(() => {
    histStateRef.current = { index: null, savedDraft: '' };
  }, []);

  const visibleMenuEntries = !narrow && !menuDismissed && Array.isArray(menuEntries)
    ? menuEntries
    : [];

  const handleKeyDown = (event) => {
    const composing = Boolean(event.nativeEvent && event.nativeEvent.isComposing);

    const clearArmedNow = isClearArmed ? isClearArmed() : Boolean(armedClear);

    // 1. Armed clear-context guard (TUI clear_confirm.rs::intercept parity):
    //    Esc cancels and restores draft; a second Shift+Tab fires immediately without waiting 5s.
    if (clearArmedNow && !composing) {
      if (event.key === 'Escape') {
        event.preventDefault();
        cancelArmClear?.();
        return;
      }
      if (
        event.key === 'Tab'
        && event.shiftKey
        && !event.ctrlKey
        && !event.altKey
        && !event.metaKey
        && !event.repeat
      ) {
        event.preventDefault();
        fireClearEarly?.(String(input || '').trim());
        resetHistoryCursor();
        return;
      }
    }

    // 2. Desktop command menu (/ $ @ #) keyboard navigation (TUI CommandMenu parity).
    if (visibleMenuEntries.length > 0 && !composing) {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        menuNavigatedRef.current = true;
        setMenuIndex((idx) => (idx + 1) % visibleMenuEntries.length);
        return;
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault();
        menuNavigatedRef.current = true;
        setMenuIndex((idx) => (idx - 1 + visibleMenuEntries.length) % visibleMenuEntries.length);
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        setMenuDismissed(true);
        return;
      }
      if ((event.key === 'Tab' || event.key === 'Enter') && !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey) {
        const picked = visibleMenuEntries[menuIndex] || visibleMenuEntries[0];
        const tok = lastCommandToken(input);
        const tokenText = tok ? (tok.sigil + tok.query).toLowerCase() : '';
        const isExact = Boolean(picked && tokenText === String(picked.cmd || '').toLowerCase());
        const shouldPick = Boolean(
          picked && (
            menuNavigatedRef.current
            || (event.key === 'Tab' && !(busy || hasLiveBackground) && !isExact)
            || (event.key === 'Enter' && !isExact)
          ),
        );
        if (shouldPick) {
          event.preventDefault();
          menuNavigatedRef.current = false;
          onPickCommand?.(picked);
          return;
        }
      }
    }

    // 3. Double Esc within 600ms while busy / draining subagents => hard interrupt.
    if (event.key === 'Escape' && (busy || hasLiveBackground)) {
      event.preventDefault();
      const now = nowFn();
      if (lastEscRef.current > 0 && now - lastEscRef.current < ESC_CANCEL_WINDOW_MS) {
        lastEscRef.current = 0;
        if (escTimerRef.current) clearTimeout(escTimerRef.current);
        setEscHint('');
        onInterrupt?.();
      } else {
        lastEscRef.current = now;
        setEscHint('再按一次 Esc 立即中断');
        if (escTimerRef.current) clearTimeout(escTimerRef.current);
        escTimerRef.current = setTimeout(() => {
          lastEscRef.current = 0;
          setEscHint('');
        }, ESC_HINT_MS);
      }
      return;
    }

    // 4. Ctrl+T: preserve context, toggle act <-> plan (TUI switch_mode parity).
    if ((event.key === 't' || event.key === 'T') && event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey && !composing) {
      if (modeKind !== 'agent' && nodeReady) {
        event.preventDefault();
        if (busy || hasLiveBackground) {
          onNotice?.(warn(MODE_BUSY_FLASH));
        } else {
          onToggleActPlan?.();
        }
        return;
      }
    }

    // 5. Shift+Tab: act -> plan; plan idle -> arm 5s /act_clear_context (TUI BackTab parity).
    if (event.key === 'Tab' && event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey && !composing) {
      if (modeKind !== 'agent' && nodeReady) {
        event.preventDefault();
        if (busy || hasLiveBackground) {
          onNotice?.(warn(MODE_BUSY_FLASH));
          return;
        }
        if (sessionAgent === 'plan') {
          if (hasImages) {
            onNotice?.(warn('清除上下文时不能附带图片'));
            return;
          }
          const raw = String(input || '');
          const trimmed = raw.trim();
          const parsed = headRest(trimmed);
          const rest = parsed ? parsed.rest : (trimmed || null);
          armClear?.(rest, raw);
          setInput('');
          resetHistoryCursor();
        } else {
          onSwitchToPlan?.();
        }
        return;
      }
    }

    const draftOrImages = Boolean(String(input || '').trim() || hasImages);

    // 6. Tab while running / subagents draining => queue draft (TUI Tab parity).
    if (event.key === 'Tab' && !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey
        && (busy || hasLiveBackground) && draftOrImages) {
      event.preventDefault();
      onQueue?.(input);
      return;
    }

    // 7. Desktop Enter while busy => steer draft verbatim (TUI running Enter parity).
    if (!mobileInput && event.key === 'Enter' && !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey
        && !composing && busy && draftOrImages) {
      event.preventDefault();
      onSteer?.(input);
      return;
    }

    // 8. ↑ / ↓ prompt history recall when cursor is on first / last line.
    if (!composing && !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey
        && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
      const target = event.target;
      const pos = target && typeof target.selectionStart === 'number' ? target.selectionStart : null;
      const collapsed = target && target.selectionStart === target.selectionEnd;
      if (collapsed) {
        if (event.key === 'ArrowUp' && isCursorOnFirstLine(input, pos)) {
          const stepped = stepPromptHistory(historyRef.current, histStateRef.current, -1, input);
          if (stepped) {
            event.preventDefault();
            histStateRef.current = stepped.nextState;
            setInput(stepped.nextInput);
            return;
          }
        }
        if (event.key === 'ArrowDown' && isCursorOnLastLine(input, pos)) {
          const stepped = stepPromptHistory(historyRef.current, histStateRef.current, 1, input);
          if (stepped) {
            event.preventDefault();
            histStateRef.current = stepped.nextState;
            setInput(stepped.nextInput);
          }
        }
      }
    }
  };

  return {
    visibleMenuEntries,
    menuIndex,
    setMenuIndex,
    escHint,
    handleKeyDown,
    recordSubmitted,
    resetHistoryCursor,
  };
}

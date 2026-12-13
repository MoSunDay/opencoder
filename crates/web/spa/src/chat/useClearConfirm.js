// useClearConfirm.js — the web side of the TUI armed clear-context guard
// (crates/tui/src/clear_confirm.rs + app_loop_confirm.rs). Arming is the
// caller's decision (sessionGates.clearGate); this hook owns ONLY the window:
//   - arm(rest, restoreDraft): swallow the composer draft (restored verbatim
//     on Esc — arming must lose nothing) and start the countdown;
//   - cancel(): drop the arm, hand back the swallowed draft;
//   - fireEarly(typed): Enter / 确认 during the live window — the composer
//     text merges into the compound rest first, then onFire(command text);
//   - expiry: the interval fires onFire(commandText(armed rest)) — the TUI
//     expiry does NOT merge composer text (app_loop_confirm.rs::confirm_tick
//     routes to fire_clear_confirm, not fire_clear_confirm_now).
// Every fire routes through the caller's `onFire`, which re-checks the
// admission gate (a guard armed while idle can meet a later turn or a mode
// change). `windowMs` is injectable so tests can run a short window.
import { useCallback, useEffect, useRef, useState } from 'react';
import { CLEAR_CONFIRM_WINDOW_MS, commandText, isExpired, mergeTyped, remainingSecs } from './sessionGates.js';

export function useClearConfirm({ onFire, windowMs = CLEAR_CONFIRM_WINDOW_MS, now = () => Date.now() }) {
  const [armed, setArmed] = useState(null);
  const [remaining, setRemaining] = useState(0);
  const armedRef = useRef(null);
  const onFireRef = useRef(onFire);
  onFireRef.current = onFire;

  const take = useCallback(() => {
    armedRef.current = null;
    setArmed(null);
    setRemaining(0);
  }, []);

  const arm = useCallback((rest, restoreDraft) => {
    const record = { rest: rest || null, restoreDraft: restoreDraft == null ? null : String(restoreDraft), armedAt: now() };
    armedRef.current = record;
    setArmed(record);
    setRemaining(remainingSecs(record.armedAt, now(), windowMs));
  }, [now, windowMs]);

  /// Esc 回撤: drop the arm, return the swallowed draft (null when nothing
  /// was armed or nothing was swallowed).
  const cancel = useCallback(() => {
    const record = armedRef.current;
    take();
    return record ? record.restoreDraft : null;
  }, [take]);

  /// Manual confirm (Enter / 确认): merge the typed text, clear the composer
  /// consumption is the caller's job (it receives the merged command text and
  /// owns dispatch + refusal restore).
  const fireEarly = useCallback((typed) => {
    const record = armedRef.current;
    if (!record) return;
    const text = commandText(mergeTyped(record.rest, typed));
    take();
    onFireRef.current(text);
  }, [take]);

  useEffect(() => {
    if (!armed) return undefined;
    const timer = setInterval(() => {
      const record = armedRef.current;
      if (!record) return;
      const at = now();
      setRemaining(remainingSecs(record.armedAt, at, windowMs));
      if (isExpired(record.armedAt, at, windowMs)) {
        const text = commandText(record.rest);
        take();
        onFireRef.current(text);
      }
    }, 250);
    return () => clearInterval(timer);
  }, [armed, now, take, windowMs]);

  const isArmed = useCallback(() => Boolean(armedRef.current), []);

  return { armed, isArmed, remaining, arm, cancel, fireEarly };
}

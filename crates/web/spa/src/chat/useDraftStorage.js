// chat/useDraftStorage.js — 会话输入草稿本地持久化（纯函数 + Hook，无 class）。
//
// 按 (nodeSel, modeKind, dialogSel || 'new') 隔离保存到 localStorage，
// 节流写入并在切后台 / pagehide / 切换会话 / 卸载时立即落盘，发送成功后清除。
import { useCallback, useEffect, useRef } from 'react';

export const DRAFT_STORAGE_PREFIX = 'oc_chat_draft_v1:';
const SAVE_DEBOUNCE_MS = 250;

export function draftStorageKey(nodeId, modeKind, dialogId) {
  if (!nodeId) return '';
  return `${DRAFT_STORAGE_PREFIX}${encodeURIComponent(nodeId)}:${modeKind || 'operator'}:${dialogId || 'new'}`;
}

export function readDraft(key) {
  if (!key || typeof window === 'undefined' || !window.localStorage) return '';
  try {
    return window.localStorage.getItem(key) || '';
  } catch {
    return '';
  }
}

export function writeDraft(key, text) {
  if (!key || typeof window === 'undefined' || !window.localStorage) return;
  try {
    const value = typeof text === 'string' ? text : '';
    if (!value) {
      window.localStorage.removeItem(key);
    } else {
      window.localStorage.setItem(key, value);
    }
  } catch {
    // Ignore quota / privacy mode errors cleanly.
  }
}

export function clearDraft(key) {
  if (!key || typeof window === 'undefined' || !window.localStorage) return;
  try {
    window.localStorage.removeItem(key);
  } catch {
    // Ignore storage errors.
  }
}

/// Compute mobile textarea maxRows (~38% of visible viewport height).
export function computeMobileMaxRows(viewportHeight) {
  const h = typeof viewportHeight === 'number' && Number.isFinite(viewportHeight) && viewportHeight > 0
    ? viewportHeight
    : 720;
  return Math.max(3, Math.min(8, Math.floor((h * 0.38 - 20) / 22)));
}

export function useDraftPersistence({ nodeSel, modeKind, dialogSel, input, setInput, initialPrompt = '' }) {
  const key = draftStorageKey(nodeSel, modeKind, dialogSel);
  const keyRef = useRef(key);
  const inputRef = useRef(input);
  const timerRef = useRef(null);
  const mountedRef = useRef({ key: '', nodeSel: '', dialogSel: null });

  inputRef.current = input;

  const flushNow = useCallback((targetKey = keyRef.current, text = inputRef.current) => {
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    if (targetKey) writeDraft(targetKey, text);
  }, []);

  const clearCurrentDraft = useCallback(() => {
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    if (keyRef.current) clearDraft(keyRef.current);
  }, []);

  // Switch / mount key transition: flush previous key, restore saved draft for new key.
  useEffect(() => {
    const prev = mountedRef.current;
    if (prev.key === key) return;

    if (prev.key) {
      flushNow(prev.key, inputRef.current);
    }
    mountedRef.current = { key, nodeSel, dialogSel };
    keyRef.current = key;

    if (!key) return;
    const saved = readDraft(key);
    // Initial auto-bind ('' -> nodeKey): keep pre-typed draft or initialPrompt if present.
    if (!prev.key) {
      if (saved && !inputRef.current) {
        setInput(saved);
      } else if (inputRef.current && inputRef.current !== initialPrompt) {
        writeDraft(key, inputRef.current);
      }
      return;
    }
    // Switching nodes while composing a brand-new unsent draft (e.g. offline node recovery):
    // carry over the unsent text if the destination node has no saved draft yet.
    if (!prev.dialogSel && !dialogSel && prev.nodeSel !== nodeSel && !saved && inputRef.current) {
      writeDraft(key, inputRef.current);
      return;
    }
    // Explicit session / mode switch: restore target session's own isolated draft.
    setInput(saved);
  }, [key, nodeSel, dialogSel, flushNow, setInput, initialPrompt]);

  // Debounced persist on text edits.
  useEffect(() => {
    if (!key) return undefined;
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      writeDraft(key, input);
    }, SAVE_DEBOUNCE_MS);
    return () => {
      if (timerRef.current) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [key, input]);

  // Flush immediately on background switch / pagehide / unmount so mobile never loses drafts.
  useEffect(() => {
    if (typeof window === 'undefined' || typeof document === 'undefined') return undefined;
    const onFlush = () => flushNow();
    const onVis = () => {
      if (document.visibilityState === 'hidden') flushNow();
    };
    window.addEventListener('pagehide', onFlush);
    document.addEventListener('visibilitychange', onVis);
    return () => {
      window.removeEventListener('pagehide', onFlush);
      document.removeEventListener('visibilitychange', onVis);
      flushNow();
    };
  }, [flushNow]);

  return { draftKey: key, clearCurrentDraft, flushDraft: flushNow };
}

// chat/useRunAttention.js — 后台完工与待确认提问的文档标题提示及可选 Web Notification（纯函数，无 class）。
import { useEffect, useRef } from 'react';

export const NOTIFICATION_PREF_KEY = 'oc_chat_notify_enabled';

function readPref() {
  try {
    return typeof localStorage !== 'undefined' ? localStorage.getItem(NOTIFICATION_PREF_KEY) : null;
  } catch {
    return null;
  }
}

function writePref(val) {
  try {
    if (typeof localStorage !== 'undefined') localStorage.setItem(NOTIFICATION_PREF_KEY, val);
  } catch {
    /* ignore storage quota/privacy failures */
  }
}

export function getNotificationPermission() {
  if (typeof window === 'undefined' || typeof window.Notification !== 'function') return 'unsupported';
  return window.Notification.permission || 'default';
}

export function isNotificationEnabled() {
  return getNotificationPermission() === 'granted' && readPref() !== '0';
}

export async function requestNotificationOptIn() {
  const perm = getNotificationPermission();
  if (perm === 'unsupported') return 'unsupported';
  if (perm === 'granted') {
    writePref('1');
    return 'granted';
  }
  if (typeof window.Notification.requestPermission !== 'function') return perm;
  try {
    const next = await window.Notification.requestPermission();
    if (next === 'granted') writePref('1');
    return next;
  } catch {
    return perm;
  }
}

export function disableNotificationOptIn() {
  writePref('0');
}

export function sendOptionalNotification(title, body) {
  if (!isNotificationEnabled()) return false;
  try {
    // eslint-disable-next-line no-new
    new window.Notification(title, { body, tag: 'opencoder-chat-attention' });
    return true;
  } catch {
    return false;
  }
}

export function useRunAttention({ busy = false, hasPendingQuestion = false }) {
  const baseTitleRef = useRef('');
  const prevBusyRef = useRef(busy);
  const prevQuestionRef = useRef(hasPendingQuestion);
  const badgeRef = useRef('');

  useEffect(() => {
    if (typeof document === 'undefined') return undefined;
    if (!baseTitleRef.current) {
      baseTitleRef.current = document.title || 'OpenCoder';
    }
    const restore = () => {
      badgeRef.current = '';
      if (baseTitleRef.current) document.title = baseTitleRef.current;
    };
    const onVis = () => {
      if (document.visibilityState === 'visible' && !hasPendingQuestion && badgeRef.current === 'done') {
        restore();
      }
    };
    document.addEventListener('visibilitychange', onVis);
    return () => {
      document.removeEventListener('visibilitychange', onVis);
      restore();
    };
  }, [hasPendingQuestion]);

  useEffect(() => {
    if (typeof document === 'undefined') return;
    if (!baseTitleRef.current) baseTitleRef.current = document.title || 'OpenCoder';
    const base = baseTitleRef.current;
    const isHidden = document.visibilityState === 'hidden';

    const questionAppeared = hasPendingQuestion && !prevQuestionRef.current;
    prevQuestionRef.current = hasPendingQuestion;

    const runFinished = prevBusyRef.current && !busy;
    prevBusyRef.current = busy;

    if (hasPendingQuestion) {
      badgeRef.current = 'question';
      document.title = `【待确认】${base}`;
      if (questionAppeared && isHidden) {
        sendOptionalNotification('OpenCoder 等待你的确认', 'Agent 提出了需要回答的问题，请返回查看。');
      }
      return;
    }

    if (badgeRef.current === 'question') {
      badgeRef.current = '';
      document.title = base;
    }

    if (runFinished && isHidden) {
      badgeRef.current = 'done';
      document.title = `【已完成】${base}`;
      sendOptionalNotification('OpenCoder 任务已完成', '后台执行的对话已结束，可返回查看结果。');
    }
  }, [busy, hasPendingQuestion]);
}

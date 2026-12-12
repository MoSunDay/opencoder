// chat/runLifecycle.js — 硬取消锁存与后台运行会话跟踪（纯函数 + React hooks，无 class）。
//
// 职责：
// 1. 硬取消锁存（对齐 TUI tui-hard-cancel-suppresses-auto-drain）：用户主动
//    /interrupt 后记录该会话处于硬取消锁存态，队列面板显示「已硬取消暂停自动续跑」；
//    显式提交新消息或点击「立即吸收」后解除锁存。
// 2. 后台运行会话追踪：运行中切往其他会话或新建草稿时，仅中止前端 SSE 订阅而
//    不取消远端执行，将原会话记入 backgroundRunningIds 以在侧栏/抽屉保留运行态徽标。
import { useCallback, useEffect, useMemo, useState } from 'react';

export function addSessionId(set, sid) {
  if (!sid) return set;
  if (set.has(sid)) return set;
  const next = new Set(set);
  next.add(sid);
  return next;
}

export function removeSessionId(set, sid) {
  if (!sid || !set.has(sid)) return set;
  const next = new Set(set);
  next.delete(sid);
  return next;
}

/// 合并运行中会话集合：服务端会话列表自带运行态标记 + 客户端切出保留的后台运行集
/// + 当前前台活跃流会话。
export function collectRunningDialogIds(dialogs, backgroundIds, activeDialogId, activeBusy) {
  const out = new Set();
  if (Array.isArray(dialogs)) {
    for (const d of dialogs) {
      if (d && d.session_id && (d.draining || d.running || d.status === 'running')) {
        out.add(d.session_id);
      }
    }
  }
  if (backgroundIds) {
    for (const id of backgroundIds) out.add(id);
  }
  if (activeBusy && activeDialogId) {
    out.add(activeDialogId);
  }
  return out;
}

export function useRunLifecycle({ nodeSel, modeKind, dialogSel, busy, streamStatus, dialogs }) {
  const [latchedIds, setLatchedIds] = useState(() => new Set());
  const [backgroundIds, setBackgroundIds] = useState(() => new Set());

  useEffect(() => {
    setLatchedIds(new Set());
    setBackgroundIds(new Set());
  }, [nodeSel, modeKind]);

  useEffect(() => {
    if (!dialogSel) return;
    if (!busy && (streamStatus === 'done' || streamStatus === 'error')) {
      setBackgroundIds((prev) => removeSessionId(prev, dialogSel));
    }
  }, [dialogSel, busy, streamStatus]);

  const markInterrupted = useCallback((sid) => {
    setLatchedIds((prev) => addSessionId(prev, sid));
  }, []);

  const clearInterrupted = useCallback((sid) => {
    setLatchedIds((prev) => removeSessionId(prev, sid));
  }, []);

  const markBackgroundRunning = useCallback((sid) => {
    setBackgroundIds((prev) => addSessionId(prev, sid));
  }, []);

  const clearBackgroundRunning = useCallback((sid) => {
    setBackgroundIds((prev) => removeSessionId(prev, sid));
  }, []);

  const runningDialogIds = useMemo(
    () => collectRunningDialogIds(dialogs, backgroundIds, dialogSel, busy),
    [dialogs, backgroundIds, dialogSel, busy],
  );

  return {
    interruptLatched: Boolean(dialogSel && latchedIds.has(dialogSel)),
    runningDialogIds,
    markInterrupted,
    clearInterrupted,
    markBackgroundRunning,
    clearBackgroundRunning,
  };
}


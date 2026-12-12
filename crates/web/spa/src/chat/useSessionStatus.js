// chat/useSessionStatus.js — 会话状态条动态状态 hook（模型、排队选模瞬态、运行计时）。
import { useCallback, useEffect, useRef, useState } from 'react';
import { apiGet } from '../api.js';
import { enqueuePendingModelPick, reconcilePendingModelPick } from './sessionStatus.js';

export function useSessionStatus({ nodeSel, dialogSel, modeKind, busy }) {
  const [nodeDefaultModel, setNodeDefaultModel] = useState('');
  const [sessionModel, setSessionModel] = useState('');
  const [pendingModelPicks, setPendingModelPicks] = useState([]);
  const [elapsedMs, setElapsedMs] = useState(0);
  const startedAtRef = useRef(null);
  const prevBusyRef = useRef(false);

  // 拉取所选节点的默认模型，便于新建草稿态尚未落库前展示当前生效模型。
  useEffect(() => {
    let alive = true;
    setNodeDefaultModel('');
    if (!nodeSel) return undefined;
    apiGet('/api/models?node_id=' + encodeURIComponent(nodeSel))
      .then((j) => {
        if (!alive) return;
        const fallback = (j && typeof j.default === 'string' && j.default)
          || (Array.isArray(j?.models) && typeof j.models[0] === 'string' ? j.models[0] : '');
        setNodeDefaultModel(fallback);
      })
      .catch(() => {
        // Best-effort readout: ModelModal surfaces explicit catalog errors when opened.
      });
    return () => { alive = false; };
  }, [nodeSel]);

  // 节点或模式切换时重置会话级模型、瞬态排队选模与计时器。
  useEffect(() => {
    setSessionModel('');
    setPendingModelPicks([]);
    setElapsedMs(0);
    startedAtRef.current = null;
    prevBusyRef.current = false;
  }, [nodeSel, modeKind]);

  // 运行计时器：busy 翻 true 起秒级递增，busy 翻 false 冻结末轮耗时（TUI display_task_ms 口径）。
  useEffect(() => {
    if (busy) {
      if (!prevBusyRef.current || startedAtRef.current === null) {
        startedAtRef.current = Date.now();
        setElapsedMs(0);
      }
      prevBusyRef.current = true;
      const id = setInterval(() => {
        if (startedAtRef.current !== null) {
          setElapsedMs(Math.max(0, Date.now() - startedAtRef.current));
        }
      }, 1000);
      return () => clearInterval(id);
    }
    if (prevBusyRef.current && startedAtRef.current !== null) {
      setElapsedMs(Math.max(0, Date.now() - startedAtRef.current));
    }
    prevBusyRef.current = false;
    return undefined;
  }, [busy]);

  // 切换或新建会话时清空瞬态排队选模与计时；保留节点默认模型作为新草稿兜底。
  const resetSessionStatus = useCallback(() => {
    setSessionModel('');
    setPendingModelPicks([]);
    setElapsedMs(0);
    startedAtRef.current = null;
    prevBusyRef.current = false;
  }, []);

  const syncSessionMeta = useCallback((meta) => {
    if (meta && typeof meta.model === 'string' && meta.model.trim()) {
      setSessionModel(meta.model.trim());
    }
  }, []);

  const handleModelPicked = useCallback(({ model, queued }) => {
    if (!model) return;
    if (queued) {
      setPendingModelPicks((prev) => enqueuePendingModelPick(prev, model));
    } else {
      setSessionModel(model);
    }
  }, []);

  const handleModelEvent = useCallback((frame) => {
    setPendingModelPicks((prev) => {
      const { list, appliedModel } = reconcilePendingModelPick(prev, frame);
      if (appliedModel) setSessionModel(appliedModel);
      return list;
    });
  }, []);

  // 会话回到空态（如删除当前会话）时清理瞬态提示。
  useEffect(() => {
    if (!dialogSel) {
      setPendingModelPicks([]);
    }
  }, [dialogSel]);

  const activeModel = sessionModel || nodeDefaultModel;

  return {
    activeModel,
    pendingModelPicks,
    elapsedMs,
    resetSessionStatus,
    syncSessionMeta,
    handleModelPicked,
    handleModelEvent,
  };
}

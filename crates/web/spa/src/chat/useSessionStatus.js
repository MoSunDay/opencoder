// chat/useSessionStatus.js — 会话状态条动态状态 hook（模型、上下文上限/压缩阈值、排队选模瞬态、运行计时锚点）。
// 性能优化：仅保存稳定的 runStartedAt / frozenElapsedMs 锚点，1Hz 计时 tick 下沉到叶子 ElapsedDuration 组件，
// 避免运行中每秒触发 ChatPanel + TranscriptView 整树重渲染。
import { useCallback, useEffect, useRef, useState } from 'react';
import { apiGet } from '../api.js';
import { enqueuePendingModelPick, reconcilePendingModelPick } from './sessionStatus.js';

const EMPTY_NODE_BUDGET = { contextLimit: null, compactionThreshold: null, modeContextLimits: null };
const EMPTY_SESSION_BUDGET = { contextLimit: null, compactionThreshold: null, agent: '' };

function positiveInt(v) {
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : null;
}

function parseModeLimits(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const shared = positiveInt(raw.shared);
  const act = positiveInt(raw.act);
  const plan = positiveInt(raw.plan);
  if (!shared && !act && !plan) return null;
  return { shared, act, plan };
}

export function useSessionStatus({ nodeSel, dialogSel, modeKind, agent = '', busy }) {
  const [nodeDefaultModel, setNodeDefaultModel] = useState('');
  const [nodeBudget, setNodeBudget] = useState(EMPTY_NODE_BUDGET);
  const [sessionModel, setSessionModel] = useState('');
  const [sessionBudget, setSessionBudget] = useState(EMPTY_SESSION_BUDGET);
  const [pendingModelPicks, setPendingModelPicks] = useState([]);
  const [runStartedAt, setRunStartedAt] = useState(null);
  const [frozenElapsedMs, setFrozenElapsedMs] = useState(0);
  const startedAtRef = useRef(null);
  const prevBusyRef = useRef(false);

  // 拉取所选节点的默认模型与上下文预算（context_limit / compaction_threshold），
  // 便于新建草稿态尚未落库前与 TUI 一致展示 thr / ctx (—/limit)。
  useEffect(() => {
    let alive = true;
    setNodeDefaultModel('');
    setNodeBudget(EMPTY_NODE_BUDGET);
    if (!nodeSel) return undefined;
    apiGet('/api/models?node_id=' + encodeURIComponent(nodeSel))
      .then((j) => {
        if (!alive) return;
        const fallback = (j && typeof j.default === 'string' && j.default)
          || (Array.isArray(j?.models) && typeof j.models[0] === 'string' ? j.models[0] : '');
        setNodeDefaultModel(fallback);
        setNodeBudget({
          contextLimit: positiveInt(j?.context_limit),
          compactionThreshold: positiveInt(j?.compaction_threshold),
          modeContextLimits: parseModeLimits(j?.mode_context_limits),
        });
      })
      .catch(() => {
        // Best-effort readout: ModelModal surfaces explicit catalog errors when opened.
      });
    return () => { alive = false; };
  }, [nodeSel]);

  // 节点或模式切换时重置会话级模型、预算覆写、瞬态排队选模与计时锚点。
  useEffect(() => {
    setSessionModel('');
    setSessionBudget(EMPTY_SESSION_BUDGET);
    setPendingModelPicks([]);
    setRunStartedAt(null);
    setFrozenElapsedMs(0);
    startedAtRef.current = null;
    prevBusyRef.current = false;
  }, [nodeSel, modeKind]);

  // 仅在 busy 状态边沿切换时更新计时锚点（TUI display_task_ms 口径，无根组件 setInterval）。
  useEffect(() => {
    if (busy) {
      if (!prevBusyRef.current || startedAtRef.current === null) {
        const now = Date.now();
        startedAtRef.current = now;
        setRunStartedAt(now);
        setFrozenElapsedMs(0);
      }
      prevBusyRef.current = true;
      return undefined;
    }
    if (prevBusyRef.current && startedAtRef.current !== null) {
      setFrozenElapsedMs(Math.max(0, Date.now() - startedAtRef.current));
      setRunStartedAt(null);
    }
    prevBusyRef.current = false;
    return undefined;
  }, [busy]);

  // 切换或新建会话时清空瞬态排队选模与计时；保留节点默认模型与预算作为新草稿兜底。
  const resetSessionStatus = useCallback(() => {
    setSessionModel('');
    setSessionBudget(EMPTY_SESSION_BUDGET);
    setPendingModelPicks([]);
    setRunStartedAt(null);
    setFrozenElapsedMs(0);
    startedAtRef.current = null;
    prevBusyRef.current = false;
  }, []);

  const syncSessionMeta = useCallback((meta) => {
    if (!meta || typeof meta !== 'object') return;
    if (typeof meta.model === 'string' && meta.model.trim()) {
      setSessionModel(meta.model.trim());
    }
    const nextLimit = positiveInt(meta.context_limit);
    const nextThr = positiveInt(meta.compaction_threshold);
    if (nextLimit || nextThr) {
      setSessionBudget({
        contextLimit: nextLimit,
        compactionThreshold: nextThr,
        agent: typeof meta.agent === 'string' ? meta.agent : '',
      });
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

  // 会话回到空态（如删除当前会话）时清理瞬态提示与会话级预算覆写。
  useEffect(() => {
    if (!dialogSel) {
      setPendingModelPicks([]);
      setSessionBudget(EMPTY_SESSION_BUDGET);
    }
  }, [dialogSel]);

  const activeModel = sessionModel || nodeDefaultModel;
  const modeKey = agent === 'act' || agent === 'plan' ? agent : 'shared';
  const modeLimit = nodeBudget.modeContextLimits?.[modeKey] || nodeBudget.contextLimit;
  const contextLimit = (sessionBudget.contextLimit && (!agent || !sessionBudget.agent || sessionBudget.agent === agent))
    ? sessionBudget.contextLimit
    : (modeLimit || sessionBudget.contextLimit || null);
  const compactionThreshold = sessionBudget.compactionThreshold || nodeBudget.compactionThreshold || null;

  return {
    activeModel,
    contextLimit,
    compactionThreshold,
    pendingModelPicks,
    runStartedAt,
    frozenElapsedMs,
    resetSessionStatus,
    syncSessionMeta,
    handleModelPicked,
    handleModelEvent,
  };
}

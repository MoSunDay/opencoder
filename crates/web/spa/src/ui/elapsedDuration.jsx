// ui/elapsedDuration.jsx — 独立叶子计时器组件（纯函数 + memo，无 class）。
// 将每秒递增 tick 隔离在叶子文本节点内，彻底避免 1Hz 计时触发 ChatPanel / TranscriptView 整树重渲染。
import { memo, useEffect, useState } from 'react';
import { formatRunDuration } from '../chat/sessionStatus.js';

export const ElapsedDuration = memo(function ElapsedDuration({
  running = false,
  startedAt = null,
  frozenMs = 0,
  prefix = '',
  className = '',
}) {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!running || startedAt == null) return undefined;
    setNow(Date.now());
    const id = setInterval(() => {
      setNow(Date.now());
    }, 1000);
    return () => clearInterval(id);
  }, [running, startedAt]);

  const ms = running && startedAt != null
    ? Math.max(0, now - startedAt)
    : (typeof frozenMs === 'number' && Number.isFinite(frozenMs) && frozenMs > 0 ? frozenMs : 0);

  if (!running && ms <= 0) return null;
  return (
    <span className={className || undefined}>
      {prefix}{formatRunDuration(ms)}
    </span>
  );
});

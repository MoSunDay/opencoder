// chat/MobileStatusStrip.jsx — 移动端输入区底部单行紧凑遥测条（耗时 / 上下文% / 后台 Shell / 子任务，纯函数无 class）。
import { memo } from 'react';
import { ElapsedDuration } from '../ui/elapsedDuration.jsx';
import { TuiSpinner } from '../ui/tuiSpinner.jsx';
import { MONO_VAR } from '../ui/mono.js';
import { contextHealth } from './sessionStatus.js';

export const MobileStatusStrip = memo(function MobileStatusStrip({
  agent = 'act',
  usage = null,
  contextLimit = null,
  compactionThreshold = null,
  busy = false,
  connecting = false,
  runStartedAt = null,
  frozenElapsedMs = 0,
  bgRunning = 0,
  bgTotal = 0,
  liveSubagents = 0,
  hasSession = false,
  canEdit = true,
  onOpenQuickSettings,
  onSuggestCompact,
  onOpenBg,
  onOpenSubtasks,
}) {
  const health = contextHealth(usage, contextLimit, compactionThreshold);
  const liveBusy = Boolean(busy || bgRunning > 0);
  const ctxWarn = health.level === 'warning' || health.level === 'error';
  const canCompact = Boolean(canEdit && hasSession && !liveBusy && onSuggestCompact);

  return (
    <div
      className="oc-mobile-status-strip"
      role="status"
      aria-label="移动端会话状态"
      style={{ fontFamily: MONO_VAR }}
    >
      <button
        type="button"
        className={`oc-mobile-stat-pill${liveBusy ? ' oc-mobile-stat-pill--busy' : ''}`}
        onClick={onOpenQuickSettings}
      >
        {liveBusy ? (
          <>
            <TuiSpinner active />
            <span>{connecting ? '连接中' : '运行'}</span>
            <ElapsedDuration running={busy} startedAt={runStartedAt} frozenMs={frozenElapsedMs} />
          </>
        ) : (
          <span>[{agent || 'act'}] 空闲</span>
        )}
      </button>

      {health.pct !== null ? (
        <button
          type="button"
          className={`oc-mobile-stat-pill oc-mobile-stat-pill--${health.level}`}
          aria-label={ctxWarn && canCompact ? '上下文偏高，点击压缩' : '上下文占用'}
          onClick={ctxWarn && canCompact ? onSuggestCompact : onOpenQuickSettings}
        >
          <span>ctx {health.pct}%</span>
        </button>
      ) : null}

      {bgTotal > 0 ? (
        <button
          type="button"
          className={`oc-mobile-stat-pill${bgRunning > 0 ? ' oc-mobile-stat-pill--warn' : ''}`}
          aria-label="打开后台 Shell 抽屉"
          onClick={onOpenBg}
        >
          <span>bg {bgRunning > 0 ? `${bgRunning}/${bgTotal}` : bgTotal}</span>
        </button>
      ) : null}

      {liveSubagents > 0 ? (
        <button
          type="button"
          className="oc-mobile-stat-pill oc-mobile-stat-pill--busy"
          aria-label="打开子任务抽屉"
          onClick={onOpenSubtasks}
        >
          <span>sub {liveSubagents}</span>
        </button>
      ) : null}
    </div>
  );
});

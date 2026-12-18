// chat/sessionStatusBar.jsx — 完全对齐 TUI 底部状态栏（crates/tui/src/render_status.rs）与排队选模瞬态提示（纯函数无 class）。
//
// 桌面端布局（输入框正下方，纯等宽终端风）：
//   左：● [act] · thr ▰▰▰▱▱▱▱▱▱▱ 30% ctx (38.4k/128k)  12s  ⠋（或 · 空闲）
//   右：双击 Esc 闪断提示 / 待切模型 / 可点击当前模型简称（点击打开 /model）
// 窄屏（≤767px）：单行精简呈现 ● [act] · ctx 30% · 模型简称（严禁横向溢出）。
import { memo } from 'react';
import { SwapOutlined } from '@ant-design/icons';
import { Tag, Tooltip } from 'antd';
import { MONO_VAR } from '../ui/mono.js';
import { formatOperatorStatusChip } from './operatorIdentity.js';
import { ElapsedDuration } from '../ui/elapsedDuration.jsx';
import { TuiSpinner } from '../ui/tuiSpinner.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import { contextHealth, formatRunDuration, shortModelName, tuiContextMeter } from './sessionStatus.js';
import './chatStatus.css';

export const PendingModelNotice = memo(function PendingModelNotice({ picks = [] }) {
  if (!Array.isArray(picks) || picks.length === 0) return null;
  return (
    <div className="oc-chat-pending-models" role="status" aria-live="polite" aria-label="排队模型切换提示">
      {picks.map((pick, index) => (
        <div key={`${pick.model}-${index}`} className="oc-chat-pending-model-row">
          <SwapOutlined aria-hidden="true" />
          <span className="oc-chat-pending-model-text">
            模型将在下一轮请求生效：{shortModelName(pick.model)}（当前请求继续使用原模型）
          </span>
        </div>
      ))}
    </div>
  );
});

export const SessionStatusBar = memo(function SessionStatusBar({
  modeKind = 'operator',
  agent = 'act',
  model = '',
  usage = null,
  contextLimit = null,
  compactionThreshold = null,
  busy = false,
  connecting = false,
  elapsedMs = 0,
  runStartedAt = null,
  frozenElapsedMs = 0,
  pendingModelPicks = [],
  onOpenModel,
  onSuggestCompact,
  onToggleMode,
  escHint = '',
  placement = 'bottom',
  operator = null,
  canEdit = true,
  hasSession = false,
  bgRunning = 0,
  bgTotal = 0,
  onOpenBg,
}) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);

  const shortModel = shortModelName(model);
  const opChip = formatOperatorStatusChip(operator);
  const health = contextHealth(usage, contextLimit, compactionThreshold);
  const durationText = formatRunDuration(elapsedMs);
  const roleLabel = agent || (modeKind === 'agent' ? '未选 Agent' : 'act');
  const isPlan = agent === 'plan';
  const meterPct = health.pct !== null ? health.pct : 0;
  const meterBar = tuiContextMeter(meterPct);

  const liveBusy = Boolean(busy || bgRunning > 0);
  const dotClass = [
    'oc-status-dot',
    liveBusy ? 'oc-status-dot--running' : 'oc-status-dot--idle',
    isPlan ? 'oc-status-dot--plan' : '',
  ].filter(Boolean).join(' ');

  const ctxTitle = health.used !== null
    ? [
      health.thresholdText && health.pct !== null ? `压缩阈值 ${health.usedText} / ${health.thresholdText}（${health.pct}%）` : null,
      health.limitText ? `上下文 ${health.usedText} / ${health.limitText}` : `最近回合 ${health.usedText} tokens`,
    ].filter(Boolean).join(' · ')
    : [
      '尚无上下文用量数据',
      health.thresholdText ? `压缩阈值 ${health.thresholdText}` : null,
      health.limitText ? `上下文上限 ${health.limitText}` : null,
    ].filter(Boolean).join(' · ');

  const ctxDesktopText = health.limitText
    ? `ctx (${health.usedText}/${health.limitText})`
    : (health.used !== null ? `ctx (${health.usedText})` : 'ctx —');

  const canPickModel = Boolean(canEdit && hasSession && onOpenModel);
  const canClickCompact = Boolean(canEdit && hasSession && !liveBusy && onSuggestCompact);
  const canToggleMode = Boolean(canEdit && modeKind !== 'agent' && onToggleMode);

  const modeBracket = (
    <span className={`oc-tui-mode-chip${isPlan ? ' oc-tui-mode-chip--plan' : ''}`}>
      [{roleLabel}]
    </span>
  );

  return (
    <div className={`oc-chat-status-wrap oc-chat-status-wrap--${placement}`}>
      <div
        className={`oc-chat-status-bar oc-chat-status-bar--${placement}${narrow ? ' oc-chat-status-bar--narrow' : ''}`}
        role="status"
        aria-label="会话状态栏"
        style={{ fontFamily: MONO_VAR }}
      >
        <span className="oc-status-group oc-status-group--primary">
          <span className={dotClass} aria-hidden="true" />
          {canToggleMode ? (
            <Tooltip title="点击或按 Ctrl+T 切换 act / plan">
              <button type="button" className="oc-status-mode-btn" onClick={onToggleMode}>
                {modeBracket}
              </button>
            </Tooltip>
          ) : modeBracket}

          {opChip ? (
            <Tooltip title={opChip.tooltip}>
              <span className={`oc-tui-op-chip${opChip.isRoot ? ' oc-tui-op-chip--root' : ''}`}>
                {opChip.label}
              </span>
            </Tooltip>
          ) : null}
          {!canEdit && opChip ? <span className="oc-tui-readonly-chip">只读</span> : null}

          <span className="oc-tui-sep" aria-hidden="true">·</span>

          <Tooltip title={ctxTitle}>
            <span className="oc-tui-ctx-group">
              {!narrow ? (
                <>
                  <span className="oc-tui-label">thr</span>
                  <span className={`oc-tui-meter oc-tui-meter--${health.level}`} aria-hidden="true">{meterBar}</span>
                  <span className={`oc-tui-pct oc-tui-meter--${health.level}`}>
                    {health.pct !== null ? `${health.pct}%` : '0%'}
                  </span>
                  <span className="oc-tui-label">{ctxDesktopText}</span>
                </>
              ) : (
                <span className={`oc-tui-meter oc-tui-meter--${health.level}`}>
                  {health.used !== null
                    ? (health.pct !== null ? `thr ${health.pct}%` : `ctx ${health.usedText}`)
                    : 'thr 0%'}
                </span>
              )}
            </span>
          </Tooltip>

          {health.suggestCompact ? (
            canClickCompact ? (
              <button
                type="button"
                className="oc-status-compact-btn"
                onClick={onSuggestCompact}
              >
                建议 /compact
              </button>
            ) : (
              <Tag className="oc-status-chip oc-status-compact-tag" color="red" style={{ marginInlineEnd: 0 }}>
                建议 /compact
              </Tag>
            )
          ) : null}

          {hasSession && (bgRunning > 0 || bgTotal > 0) ? (
            <Tooltip title="查看与管理当前会话后台 Shell (/bg)">
              <button
                type="button"
                className={`oc-status-bg-btn${bgRunning > 0 ? ' oc-status-bg-btn--running' : ''}`}
                data-bg-running={bgRunning}
                onClick={onOpenBg}
              >
                {bgRunning > 0 ? `后台 ${bgRunning}` : `后台 ${bgTotal}`}
              </button>
            </Tooltip>
          ) : null}

          <span className={`oc-status-run${liveBusy ? ' oc-status-run--busy' : ''}`}>
            {busy ? (
              <>
                {runStartedAt != null ? (
                  <ElapsedDuration running startedAt={runStartedAt} frozenMs={frozenElapsedMs} className="oc-tui-timer" />
                ) : (
                  <span className="oc-tui-timer">{durationText}</span>
                )}
                <TuiSpinner active={busy} />
                {connecting ? <span>连接中</span> : null}
              </>
            ) : bgRunning > 0 ? (
              <>
                <TuiSpinner active />
                <span>{`bg: ${bgRunning}`}</span>
              </>
            ) : (frozenElapsedMs > 0 || elapsedMs > 0) ? (
              <span>
                {narrow
                  ? formatRunDuration(frozenElapsedMs > 0 ? frozenElapsedMs : elapsedMs)
                  : `耗时 ${formatRunDuration(frozenElapsedMs > 0 ? frozenElapsedMs : elapsedMs)}`}
              </span>
            ) : !narrow ? (
              <span className="oc-tui-idle">· 空闲</span>
            ) : null}
          </span>
        </span>

        <span className="oc-status-group oc-status-group--metrics">
          {!narrow && escHint ? (
            <span className="oc-status-esc-hint" role="alert">{escHint}</span>
          ) : null}

          {pendingModelPicks.length > 0 ? (
            <Tag
              className="oc-status-chip oc-status-queued-model"
              color="cyan"
              icon={<SwapOutlined aria-hidden="true" />}
              style={{ marginInlineEnd: 0 }}
            >
              {narrow ? `待切 ${pendingModelPicks.length}` : `下轮切换 ${shortModelName(pendingModelPicks[pendingModelPicks.length - 1].model)}`}
            </Tag>
          ) : null}

          <Tooltip title={model || '使用节点默认模型'}>
            {canPickModel ? (
              <button
                type="button"
                className="oc-status-model oc-status-model--btn"
                onClick={onOpenModel}
                style={{ fontFamily: MONO_VAR }}
              >
                {shortModel || '默认模型'}
              </button>
            ) : (
              <span className={`oc-status-model${shortModel ? '' : ' oc-status-model--muted'}`}>
                {shortModel || '默认模型'}
              </span>
            )}
          </Tooltip>
        </span>
      </div>
    </div>
  );
});

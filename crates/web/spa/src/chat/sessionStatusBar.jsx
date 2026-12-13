// chat/sessionStatusBar.jsx — TUI 对等会话状态栏与排队选模瞬态提示（纯展示组件，无 class）。
//
// 桌面端默认置于输入框下方（对齐 TUI render_status.rs）：
//   左：状态点 + 模式/Agent（可点击切换 act/plan）+ 当前模型（可点击切换）
//   右：TUI 键位提示 / 双击 Esc 闪断提示 + ctx%（>80% 提示 /compact）+ 待切模型 + 运行计时。
import { ClockCircleOutlined, LoadingOutlined, SwapOutlined } from '@ant-design/icons';
import { Tag, Tooltip, Typography } from 'antd';
import { MONO_VAR } from '../ui/mono.js';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import { contextHealth, formatRunDuration, shortModelName } from './sessionStatus.js';
import './chatStatus.css';

const { Text } = Typography;

const CTX_TAG_COLOR = {
  idle: 'default',
  neutral: 'blue',
  ok: 'green',
  warning: 'orange',
  error: 'red',
};

function agentTagColor(agent, modeKind) {
  if (agent === 'plan') return 'orange';
  if (modeKind === 'agent') return 'purple';
  return 'blue';
}

export function PendingModelNotice({ picks = [] }) {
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
}

export function SessionStatusBar({
  modeKind = 'operator',
  agent = 'act',
  model = '',
  usage = null,
  contextLimit = null,
  busy = false,
  connecting = false,
  elapsedMs = 0,
  pendingModelPicks = [],
  onOpenModel,
  onSuggestCompact,
  onToggleMode,
  escHint = '',
  placement = 'bottom',
  canEdit = true,
  hasSession = false,
}) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const shortModel = shortModelName(model);
  const health = contextHealth(usage, contextLimit);
  const durationText = formatRunDuration(elapsedMs);
  const roleLabel = agent || (modeKind === 'agent' ? '未选 Agent' : 'act');
  const dotClass = [
    'oc-status-dot',
    busy ? 'oc-status-dot--running' : 'oc-status-dot--idle',
    agent === 'plan' ? 'oc-status-dot--plan' : '',
    modeKind === 'agent' ? 'oc-status-dot--agent' : '',
  ].filter(Boolean).join(' ');

  const ctxLabel = (() => {
    if (health.pct !== null) {
      return narrow
        ? `ctx ${health.pct}%`
        : `ctx ${health.usedText}/${health.limitText} (${health.pct}%)`;
    }
    if (health.used !== null) {
      return `ctx ${health.usedText}`;
    }
    return health.limitText && !narrow ? `ctx —/${health.limitText}` : 'ctx —';
  })();

  const ctxTitle = health.used !== null
    ? (health.limitText
      ? `上下文已用 ${health.usedText} / ${health.limitText}（${health.pct}%）`
      : `最近回合累计 ${health.usedText} tokens`)
    : '尚无上下文用量数据';

  const canPickModel = Boolean(canEdit && hasSession && onOpenModel);
  const canClickCompact = Boolean(canEdit && hasSession && !busy && onSuggestCompact);
  const canToggleMode = Boolean(canEdit && modeKind !== 'agent' && onToggleMode);

  const modeBadge = (
    <Tag
      className="oc-status-chip oc-status-agent"
      color={agentTagColor(agent, modeKind)}
      style={{ marginInlineEnd: 0 }}
    >
      {roleLabel}
    </Tag>
  );

  return (
    <div className={`oc-chat-status-wrap oc-chat-status-wrap--${placement}`}>
      <div
        className={`oc-chat-status-bar oc-chat-status-bar--${placement}${narrow ? ' oc-chat-status-bar--narrow' : ''}`}
        role="status"
        aria-label="会话状态栏"
      >
        <span className="oc-status-group oc-status-group--primary">
          <span className={dotClass} aria-hidden="true" />
          {canToggleMode ? (
            <Tooltip title="点击或按 Ctrl+T 切换 act / plan">
              <button
                type="button"
                className="oc-status-mode-btn"
                onClick={onToggleMode}
              >
                {modeBadge}
              </button>
            </Tooltip>
          ) : modeBadge}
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
              <Text
                className="oc-status-model"
                type={shortModel ? undefined : 'secondary'}
                style={{ fontFamily: MONO_VAR }}
              >
                {shortModel || '默认模型'}
              </Text>
            )}
          </Tooltip>
          {!narrow && placement === 'bottom' ? (
            escHint ? (
              <span className="oc-status-esc-hint" role="alert">{escHint}</span>
            ) : (
              <span className="oc-status-tui-hint" aria-hidden="true">
                {busy
                  ? 'Enter 追加 · Tab 排队 · 双击 Esc 中断'
                  : (modeKind === 'agent' ? '/ 命令 · $ 技能 · @ Agent' : 'Ctrl+T 模式 · Tab 排队 · / 命令')}
              </span>
            )
          ) : null}
        </span>

        <span className="oc-status-group oc-status-group--metrics">
          <Tooltip title={ctxTitle}>
            <Tag
              className={`oc-status-chip oc-status-ctx oc-status-ctx--${health.level}`}
              color={CTX_TAG_COLOR[health.level]}
              style={{ marginInlineEnd: 0, fontFamily: MONO_VAR }}
            >
              {ctxLabel}
            </Tag>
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

          <span
            className={`oc-status-run${busy ? ' oc-status-run--busy' : ''}`}
            style={{ fontFamily: MONO_VAR }}
          >
            {busy ? (
              <>
                <LoadingOutlined spin aria-hidden="true" />
                <span>{connecting ? '连接中' : (narrow ? '' : '运行中')} {durationText}</span>
              </>
            ) : elapsedMs > 0 ? (
              <>
                <ClockCircleOutlined aria-hidden="true" />
                <span>{narrow ? durationText : `耗时 ${durationText}`}</span>
              </>
            ) : !narrow ? (
              <span>空闲</span>
            ) : null}
          </span>
        </span>
      </div>
    </div>
  );
}

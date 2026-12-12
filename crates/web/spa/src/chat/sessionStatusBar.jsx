// chat/sessionStatusBar.jsx — TUI 对等会话状态条与排队选模瞬态提示（纯展示组件，无 class）。
//
// 桌面（≥768px）：状态点 + 模式/Agent 徽标 + 当前模型简称（Tooltip 完整 ID）
//                + 上下文窗口用量/占比（>40% 警告、>80% 危险并提示 /compact）
//                + 运行态/冻结耗时秒级计时器。
// 窄屏（≤767px）：折叠次要项（隐藏 token 明细与静态空闲字样），以高信息密度
//                单行呈现「模型简称 + 模式 + ctx% / 运行耗时」，严禁横向溢出。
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

  return (
    <div className="oc-chat-status-wrap">
      <div
        className={`oc-chat-status-bar${narrow ? ' oc-chat-status-bar--narrow' : ''}`}
        role="status"
        aria-label="会话状态栏"
      >
        <span className="oc-status-group oc-status-group--primary">
          <span className={dotClass} aria-hidden="true" />
          <Tag
            className="oc-status-chip oc-status-agent"
            color={agentTagColor(agent, modeKind)}
            style={{ marginInlineEnd: 0 }}
          >
            {roleLabel}
          </Tag>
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

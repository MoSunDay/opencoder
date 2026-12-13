// chat/chatTopControls.jsx — 会话顶栏控制组（桌面轻量单行顶栏 / 移动端收纳进底部快捷设置 Sheet，纯函数无 class）。
import { useState } from 'react';
import { Button } from 'antd';
import { BellOutlined } from '@ant-design/icons';
import { ChatToolbar } from './chatToolbar.jsx';
import { disableNotificationOptIn, getNotificationPermission, isNotificationEnabled, requestNotificationOptIn } from './useRunAttention.js';
import { SessionStatusBar } from './sessionStatusBar.jsx';
import { contextHealth, shortModelName } from './sessionStatus.js';

export function formatMobileTopSummary({ nodes, nodeSel, modeKind, sessionAgent, activeModel }) {
  const nodeLabel = (nodes || []).find((n) => n.id === nodeSel)?.name || nodeSel || '未选节点';
  return [nodeLabel, sessionAgent || modeKind, shortModelName(activeModel)]
    .filter(Boolean)
    .join(' · ');
}

export function isMobileContextCritical(usage) {
  return contextHealth(usage).level === 'error';
}

export function ChatTopControls({
  showMode,
  modeKind,
  onModeChange,
  sessionAgent,
  agents,
  selectedAgent,
  canEdit,
  onAgentChange,
  hasNode,
  onOpenModel,
  onOpenSubtasks,
  subtaskCount,
  onOpenReview,
  onOpenPromoteTodo,
  sessionId,
  busy,
  connecting,
  activeModel,
  usage,
  elapsedMs,
  pendingModelPicks,
  onOpenLaunch,
  onSuggestCompact,
  onToggleMode,
  escHint = '',
  includeStatusBar = false,
  closeSheet,
}) {
  const wrap = (fn) => () => {
    closeSheet?.();
    fn?.();
  };
  return (
    <>
      <ChatToolbar
        showMode={showMode}
        modeKind={modeKind}
        onModeChange={onModeChange}
        sessionAgent={sessionAgent}
        agents={agents}
        selectedAgent={selectedAgent}
        canEdit={canEdit}
        onAgentChange={onAgentChange}
        hasNode={hasNode}
        onOpenModel={wrap(onOpenModel)}
        onOpenSubtasks={wrap(onOpenSubtasks)}
        subtaskCount={subtaskCount}
        onOpenReview={wrap(onOpenReview)}
        onOpenPromoteTodo={wrap(onOpenPromoteTodo)}
        sessionId={sessionId}
        busy={busy}
        onOpenLaunch={wrap(onOpenLaunch)}
      />
      {(includeStatusBar || closeSheet) && hasNode ? (
        <SessionStatusBar
          modeKind={modeKind}
          agent={sessionAgent}
          model={activeModel}
          usage={usage}
          busy={busy}
          connecting={connecting}
          elapsedMs={elapsedMs}
          pendingModelPicks={pendingModelPicks}
          canEdit={canEdit}
          hasSession={Boolean(sessionId)}
          onOpenModel={wrap(onOpenModel)}
          onSuggestCompact={wrap(onSuggestCompact)}
          onToggleMode={wrap(onToggleMode)}
          escHint={escHint}
          placement={closeSheet ? 'sheet' : 'bottom'}
        />
      ) : null}
      {closeSheet ? <NotificationOptInControl /> : null}
    </>
  );
}

function NotificationOptInControl() {
  const [perm, setPerm] = useState(() => getNotificationPermission());
  const [enabled, setEnabled] = useState(() => isNotificationEnabled());
  if (perm === 'unsupported') return null;
  const toggle = async () => {
    if (enabled) {
      disableNotificationOptIn();
      setEnabled(false);
      return;
    }
    const next = await requestNotificationOptIn();
    setPerm(next);
    setEnabled(isNotificationEnabled());
  };
  return (
    <div style={{ marginTop: 10, paddingTop: 10, borderTop: '1px solid var(--oc-border)', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
      <span style={{ fontSize: 12, color: 'var(--oc-text-secondary)' }}>
        <BellOutlined style={{ marginRight: 6 }} />
        后台完成 / 提问系统通知
      </span>
      <Button size="small" type={enabled ? 'primary' : 'default'} disabled={perm === 'denied'} onClick={toggle}>
        {perm === 'denied' ? '已被浏览器禁止' : (enabled ? '已开启' : '开启通知')}
      </Button>
    </div>
  );
}

export function ChatBottomStatusBar({
  modeKind,
  sessionAgent,
  activeModel,
  usage,
  busy,
  connecting,
  elapsedMs,
  pendingModelPicks,
  canEdit,
  sessionId,
  onOpenModel,
  onSuggestCompact,
  onToggleMode,
  escHint,
}) {
  return (
    <SessionStatusBar
      modeKind={modeKind}
      agent={sessionAgent}
      model={activeModel}
      usage={usage}
      busy={busy}
      connecting={connecting}
      elapsedMs={elapsedMs}
      pendingModelPicks={pendingModelPicks}
      canEdit={canEdit}
      hasSession={Boolean(sessionId)}
      onOpenModel={onOpenModel}
      onSuggestCompact={onSuggestCompact}
      onToggleMode={onToggleMode}
      escHint={escHint}
      placement="bottom"
    />
  );
}

// chat/chatTopControls.jsx — 会话顶栏控制组与底部 TUI 状态栏装配（纯函数无 class）。
import { useState } from 'react';
import { Button } from 'antd';
import { BellOutlined } from '@ant-design/icons';
import { ChatToolbar } from './chatToolbar.jsx';
import { formatOperatorTriggerLabel } from './operatorSelectModel.js';
import { disableNotificationOptIn, getNotificationPermission, isNotificationEnabled, requestNotificationOptIn } from './useRunAttention.js';
import { SessionStatusBar } from './sessionStatusBar.jsx';
import { contextHealth, shortModelName } from './sessionStatus.js';

export function formatMobileTopSummary({
  selectedOperator,
  nodes,
  nodeSel,
  sessionAgent,
  activeModel,
}) {
  const opLabel = selectedOperator
    ? formatOperatorTriggerLabel(selectedOperator)
    : ((nodes || []).find((n) => n.id === nodeSel)?.name || nodeSel || '未选 Operator');
  return [opLabel, sessionAgent || 'act', shortModelName(activeModel)]
    .filter(Boolean)
    .join(' · ');
}

export function isMobileContextCritical(usage) {
  return contextHealth(usage).level === 'error';
}

export function ChatTopControls({
  nodes,
  nodeSel,
  onNodeChange,
  operatorSelectGroups,
  operators,
  operatorSel,
  selectedOperator,
  onOperatorChange,
  nodeSelectRef,
  nodeDisabled,
  sessionAgent,
  canEdit,
  onAgentChange,
  hasNode,
  sidebarCollapsed = false,
  onToggleSidebar,
  dialogCount = 0,
  hasRunningDialogs = false,
  fullscreen,
  onToggleFullscreen,
  onOpenModel,
  sessionId,
  busy,
  connecting,
  activeModel,
  usage,
  elapsedMs,
  pendingModelPicks,
  onSuggestCompact,
  onToggleMode,
  escHint = '',
  includeStatusBar = false,
  closeSheet,
}) {
  const wrap = (fn) => (...args) => {
    closeSheet?.();
    fn?.(...args);
  };
  return (
    <>
      <ChatToolbar
        nodes={nodes}
        nodeSel={nodeSel}
        onNodeChange={wrap(onNodeChange)}
        operatorSelectGroups={operatorSelectGroups}
        operators={operators}
        operatorSel={operatorSel}
        selectedOperator={selectedOperator}
        onOperatorChange={wrap(onOperatorChange)}
        nodeSelectRef={closeSheet ? undefined : nodeSelectRef}
        nodeDisabled={nodeDisabled}
        sessionAgent={sessionAgent}
        canEdit={canEdit}
        onAgentChange={onAgentChange}
        hasNode={hasNode}
        sidebarCollapsed={sidebarCollapsed}
        onToggleSidebar={onToggleSidebar}
        dialogCount={dialogCount}
        hasRunningDialogs={hasRunningDialogs}
        fullscreen={fullscreen}
        onToggleFullscreen={wrap(onToggleFullscreen)}
        showFullscreenButton={!closeSheet}
      />
      {(includeStatusBar || closeSheet) && hasNode ? (
        <SessionStatusBar
          modeKind="operator"
          operator={selectedOperator}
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

export function ChatBottomStatusBar({
  selectedOperator = null,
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
      modeKind="operator"
      operator={selectedOperator}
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

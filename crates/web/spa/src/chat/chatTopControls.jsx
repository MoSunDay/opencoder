// chat/chatTopControls.jsx — 会话顶栏控制组（桌面内联 / 移动端收纳进底部快捷设置 Sheet，纯函数无 class）。
import { ChatToolbar } from './chatToolbar.jsx';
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
      {hasNode ? (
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
        />
      ) : null}
    </>
  );
}

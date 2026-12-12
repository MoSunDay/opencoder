// chat/chatComposerArea.jsx — 会话底部输入区聚合容器（纯函数组件，无 class）。
import { ClearConfirmBar } from './ClearConfirmBar.jsx';
import { CommandMenuPopover } from './CommandMenuPopover.jsx';
import { ConversationInput } from './conversationInput.jsx';
import { MobileComposerActions } from './mobileComposerActions.jsx';
import { PendingModelNotice } from './sessionStatusBar.jsx';
import { QueuePanel } from '../queuePanel.jsx';

export function ChatComposerArea({
  pendingModelPicks,
  hasNode,
  dialogSel,
  queueVersion,
  sessionAgent,
  interruptLatched,
  onClearInterrupted,
  notice,
  onEditRow,
  armedClear,
  clearRemaining,
  onConfirmClear,
  onCancelClear,
  menuEntries,
  onPickCommand,
  onInsertDirect,
  modeKind,
  nodeReady,
  skills,
  agents,
  workspaceFiles,
  onToggleActPlan,
  onOpenModel,
  onOpenPromoteTodo,
  composerBoxRef,
  input,
  onInputChange,
  onSend,
  onInterrupt,
  onKeyDown,
  onQueue,
  busy,
  liveSubagents,
  submitting,
  viewportHeight,
  attachments,
}) {
  const canQueue = Boolean(String(input || '').trim() || (attachments && attachments.list && attachments.list.length > 0));
  return (
    <>
      <PendingModelNotice picks={pendingModelPicks} />
      <QueuePanel
        sessionId={hasNode ? dialogSel : null}
        refreshSignal={queueVersion}
        planActive={sessionAgent === 'plan'}
        interruptLatched={interruptLatched}
        onSteerSubmitted={onClearInterrupted}
        onNotice={notice}
        onEditRow={onEditRow}
      />

      {armedClear ? (
        <ClearConfirmBar
          remaining={clearRemaining}
          onConfirm={onConfirmClear}
          onCancel={onCancelClear}
        />
      ) : null}

      <div style={{ marginTop: 8, position: 'relative' }}>
        <CommandMenuPopover entries={menuEntries} onPick={onPickCommand} />
        <MobileComposerActions
          input={input}
          modeKind={modeKind}
          sessionAgent={sessionAgent}
          sessionId={dialogSel}
          nodeReady={nodeReady}
          canQueue={canQueue}
          skills={skills}
          agents={agents}
          workspaceFiles={workspaceFiles}
          menuEntries={menuEntries}
          onToggleActPlan={onToggleActPlan}
          onOpenModel={onOpenModel}
          onOpenPromoteTodo={onOpenPromoteTodo}
          onQueue={() => onQueue(input)}
          onPickCommand={onPickCommand}
          onInsertDirect={onInsertDirect}
        />
        <div ref={composerBoxRef} style={{ display: 'flex', gap: 8, alignItems: 'flex-start' }}>
          <div style={{ flex: 1, minWidth: 0 }}>
            <ConversationInput
              value={input}
              onChange={onInputChange}
              onSubmit={onSend}
              onCancel={onInterrupt}
              onKeyDown={onKeyDown}
              onQueue={(draft) => onQueue((typeof draft === 'string' && draft.trim()) || input)}
              queueHotkey={busy || liveSubagents > 0}
              loading={busy}
              submitting={submitting}
              viewportHeight={viewportHeight}
              disabled={!nodeReady}
              placeholder="输入提示词，Enter 发送，Shift+Enter 换行"
              attachments={attachments.list}
              attachError={attachments.error}
              attachHint={attachments.hint}
              attachProcessing={attachments.processing}
              onAttachFiles={attachments.addFiles}
              onAttachText={attachments.addText}
              onRemoveAttachment={attachments.remove}
            />
          </div>
        </div>
      </div>
    </>
  );
}

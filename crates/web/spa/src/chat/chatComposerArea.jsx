// chat/chatComposerArea.jsx — 会话底部输入区聚合容器（对齐 TUI：Queue → Composer → Bottom Status Bar，纯函数无 class）。
import { ClearConfirmBar } from './ClearConfirmBar.jsx';
import { CommandMenuPopover } from './CommandMenuPopover.jsx';
import { ConversationInput, DEFAULT_DESKTOP_PLACEHOLDER } from './conversationInput.jsx';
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
  visibleMenuEntries,
  menuIndex = 0,
  onHoverMenuIndex,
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
  busy,
  submitting,
  viewportHeight,
  attachments,
  bottomStatusBar,
}) {
  const promptTone = modeKind === 'agent' ? 'agent' : (sessionAgent === 'plan' ? 'plan' : 'act');

  return (
    <div className="oc-chat-composer-dock">
      <PendingModelNotice picks={pendingModelPicks} />
      <QueuePanel
        sessionId={hasNode ? dialogSel : null}
        refreshSignal={queueVersion}
        planActive={sessionAgent === 'plan'}
        interruptLatched={interruptLatched}
        hideWhenEmpty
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

      <div className="oc-chat-composer-wrap">
        <CommandMenuPopover
          entries={visibleMenuEntries !== undefined ? visibleMenuEntries : menuEntries}
          activeIndex={menuIndex}
          onHoverIndex={onHoverMenuIndex}
          onPick={onPickCommand}
        />
        <MobileComposerActions
          input={input}
          modeKind={modeKind}
          sessionAgent={sessionAgent}
          sessionId={dialogSel}
          nodeReady={nodeReady}
          skills={skills}
          agents={agents}
          workspaceFiles={workspaceFiles}
          menuEntries={menuEntries}
          onToggleActPlan={onToggleActPlan}
          onOpenModel={onOpenModel}
          onOpenPromoteTodo={onOpenPromoteTodo}
          onPickCommand={onPickCommand}
          onInsertDirect={onInsertDirect}
        />
        <div ref={composerBoxRef} className="oc-chat-composer-box">
          <ConversationInput
            value={input}
            onChange={onInputChange}
            onSubmit={onSend}
            onCancel={onInterrupt}
            onKeyDown={onKeyDown}
            loading={busy}
            submitting={submitting}
            viewportHeight={viewportHeight}
            disabled={!nodeReady}
            showPromptGlyph
            promptTone={promptTone}
            placeholder={DEFAULT_DESKTOP_PLACEHOLDER}
            attachments={attachments.list}
            attachError={attachments.error}
            attachHint={attachments.hint}
            attachProcessing={attachments.processing}
            onAttachFiles={attachments.addFiles}
            onAttachText={attachments.addText}
            onRemoveAttachment={attachments.remove}
          />
        </div>
        {bottomStatusBar || null}
      </div>
    </div>
  );
}

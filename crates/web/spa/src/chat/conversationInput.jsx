import { Children, cloneElement, isValidElement } from 'react';
import { Sender } from '@ant-design/x';
import { Alert } from 'antd';
import { EditButton, useCanEdit } from '../ui/permissions.jsx';

// Shared by the Agent page and embedded project conversations.
//
// Two session-lane entries live here (chat.jsx owns the gate logic, this
// wrapper only routes):
//   - `onQueue` + the「排队」suffix button: POST delivery='queue' — safe at any
//     time (busy: the runner takes it at the next boundary; idle: any delivery
//     admits). `queueHotkey` additionally captures Tab (default browser focus
//     change otherwise) into the same queue path — TUI Tab parity, only while
//     a run is in flight and a draft exists;
//   - `onKeyDown` passes through to the caller FIRST: it may preventDefault
//     (Esc cancelling an armed clear-confirm, Tab queueing) and this wrapper
//     then steps aside; every other key keeps Sender's own Enter/Shift+Enter
//     contract (a `false` return still vetoes the send).
//
// Touch targets: the queue button (`oc-chat-queue-btn`) and Sender's own
// send / loading button (`oc-chat-send-btn`) carry stable classes so app.css
// `@media (pointer: coarse)` can grow them to 40px without touching the
// desktop size.
const SEND_BUTTON_CLASS = 'oc-chat-send-btn';

/// Tag every action button Sender rendered (send, or the loading/stop button
/// it swaps in) with the class; anything else in the presets flex stays as is.
function withSendClass(actionNode) {
  if (!isValidElement(actionNode)) return actionNode;
  const children = Children.map(actionNode.props.children, (child) => (
    isValidElement(child)
      ? cloneElement(child, { className: [SEND_BUTTON_CLASS, child.props.className].filter(Boolean).join(' ') })
      : child
  ));
  return cloneElement(actionNode, {}, children);
}

export function ConversationInput({ onQueue, queueHotkey, onKeyDown, ...props }) {
  const canEdit = useCanEdit();
  if (!canEdit) return <Alert type="info" title="只读模式：可以查看对话和执行过程。" />;
  const handleKeyDown = (event) => {
    onKeyDown?.(event);
    if (event.defaultPrevented) return; // handled: armed-cancel / queued via Tab
  };
  // NodeRender form: prepend the queue entry while KEEPING Sender's default
  // suffix (send/stop button) — a plain element would REPLACE the actions.
  const renderSuffix = (actionNode) => (onQueue
    ? (
      <>
        <EditButton
          aria-label="排队"
          title="运行中排队，空闲时等同发送"
          className="oc-chat-queue-btn"
          size="small"
          style={{ marginRight: 8 }}
          onClick={() => onQueue()}
        >
          排队
        </EditButton>
        {withSendClass(actionNode)}
      </>
    )
    : withSendClass(actionNode));
  return (
    <Sender
      {...props}
      onKeyDown={handleKeyDown}
      suffix={props.suffix !== undefined ? props.suffix : renderSuffix}
    />
  );
}

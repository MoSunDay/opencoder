import { Children, cloneElement, isValidElement, useRef, useState } from 'react';
import { Sender } from '@ant-design/x';
import { Alert } from 'antd';
import { CloseOutlined, PaperClipOutlined } from '@ant-design/icons';
import { EditButton, useCanEdit } from '../ui/permissions.jsx';
import { IMAGE_ACCEPT } from './attachments.js';
import { safeImageSrc } from '../ui/imageSrc.js';

// Shared by the Agent page and embedded project conversations.
//
// Session-lane entries live here (chat.jsx owns the gate logic, this wrapper
// only routes):
//   - `onQueue` + the「排队」suffix button: POST delivery='queue' — safe at any
//     time (busy: the runner takes it at the next boundary; idle: any delivery
//     admits). `queueHotkey` additionally captures Tab (default browser focus
//     change otherwise) into the same queue path — TUI Tab parity, only while
//     a run is in flight and a draft exists;
//   - `onKeyDown` passes through to the caller FIRST: it may preventDefault
//     (Esc cancelling an armed clear-confirm, Tab queueing) and this wrapper
//     then steps aside; every other key keeps Sender's own Enter/Shift+Enter
//     contract (a `false` return still vetoes the send);
//   - attachments (optional): paperclip picker, clipboard files, pasted data
//     URI / http(s) image URLs and drag&drop. Sender disables its send button
//     on empty text, so an image-only draft clones the send button enabled and
//     submits `('' , 'steer')` itself.
//
// Touch targets: the queue button (`oc-chat-queue-btn`), the attach button
// (`oc-chat-attach-btn`) and Sender's own send / loading button
// (`oc-chat-send-btn`) carry stable classes so app.css
// `@media (pointer: coarse)` can grow them to 40px without touching the
// desktop size.
const SEND_BUTTON_CLASS = 'oc-chat-send-btn';

/// Tag every action button Sender rendered (send, or the loading/stop button
/// it swaps in) with the class; anything else in the presets flex stays as is.
/// With attachments present the send button is also re-enabled (Sender ties it
/// to non-empty text) — only when the composer itself is not disabled.
function withSendClass(actionNode, { components, forceSend }) {
  if (!isValidElement(actionNode)) return actionNode;
  const children = Children.map(actionNode.props.children, (child) => {
    if (!isValidElement(child)) return child;
    const extra = forceSend && components && child.type === components.SendButton
      ? { disabled: false }
      : {};
    return cloneElement(child, {
      ...extra,
      className: [SEND_BUTTON_CLASS, child.props.className].filter(Boolean).join(' '),
    });
  });
  return cloneElement(actionNode, {}, children);
}

/// Thumbnail strip for the pending attachments + the last attach error.
function AttachmentsBar({ attachments, onRemove, error }) {
  if (!(attachments && attachments.length) && !error) return null;
  return (
    <div className="oc-chat-attachments" aria-label="待发送图片">
      {(attachments || []).map((item) => (
        <span key={item.id} className="oc-chat-attachment">
          <img src={safeImageSrc(item.dataUrl) || undefined} alt={item.name} />
          <button
            type="button"
            className="oc-chat-attachment-remove"
            aria-label={`移除图片 ${item.name}`}
            onClick={() => onRemove?.(item.id)}
          >
            <CloseOutlined aria-hidden />
          </button>
        </span>
      ))}
      {error ? <span className="oc-chat-attachment-error" role="alert">{error}</span> : null}
    </div>
  );
}

export function ConversationInput({
  onQueue,
  queueHotkey,
  onKeyDown,
  attachments,
  onAttachFiles,
  onAttachText,
  onRemoveAttachment,
  attachError,
  ...props
}) {
  const canEdit = useCanEdit();
  const fileRef = useRef(null);
  const [dropActive, setDropActive] = useState(false);
  if (!canEdit) return <Alert type="info" title="只读模式：可以查看对话和执行过程。" />;
  const imageCount = attachments?.length || 0;
  const hasText = !!String(props.value || '').trim();
  const handleKeyDown = (event) => {
    onKeyDown?.(event);
    if (event.defaultPrevented) return; // handled: armed-cancel / queued via Tab
    // Image-only Enter: Sender refuses to submit empty text, so the wrapper
    // dispatches the send itself and returns false to veto Sender's own path.
    if (event.key === 'Enter' && !event.shiftKey && !event.ctrlKey && !event.altKey
      && !event.metaKey && !event.nativeEvent.isComposing && imageCount > 0 && !hasText
      && !props.disabled && !props.loading) {
      event.preventDefault();
      props.onSubmit?.('', 'steer');
      return false;
    }
    return undefined;
  };
  // NodeRender form: prepend the queue entry while KEEPING Sender's default
  // suffix (send/stop button) — a plain element would REPLACE the actions.
  const renderSuffix = (actionNode, info) => (onQueue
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
        {withSendClass(actionNode, {
          components: info?.components,
          forceSend: imageCount > 0 && !props.disabled,
        })}
      </>
    )
    : withSendClass(actionNode, {
      components: info?.components,
      forceSend: imageCount > 0 && !props.disabled,
    }));
  const renderPrefix = onAttachFiles ? (
    <>
      <input
        ref={fileRef}
        type="file"
        accept={IMAGE_ACCEPT}
        multiple
        hidden
        aria-hidden
        tabIndex={-1}
        data-testid="attach-image-input"
        onChange={(event) => {
          onAttachFiles(event.target.files);
          event.target.value = '';
        }}
      />
      <EditButton
        aria-label="添加图片"
        title="添加图片（PNG / JPEG / WebP / GIF，最多 6 张，单张 4 MiB）"
        className="oc-chat-attach-btn"
        size="small"
        icon={<PaperClipOutlined aria-hidden />}
        onClick={() => fileRef.current?.click()}
      />
    </>
  ) : null;
  const dragProps = onAttachFiles
    ? {
      onDragOver: (event) => {
        if (!event.dataTransfer?.types?.includes('Files')) return;
        event.preventDefault();
        setDropActive(true);
      },
      onDragLeave: () => setDropActive(false),
      onDrop: (event) => {
        if (!event.dataTransfer?.files?.length) return;
        event.preventDefault();
        setDropActive(false);
        onAttachFiles(event.dataTransfer.files);
      },
    }
    : {};
  return (
    <div className={dropActive ? 'oc-chat-drop-active' : undefined} {...dragProps}>
      <Sender
        {...props}
        onKeyDown={handleKeyDown}
        onPasteFile={onAttachFiles ? (files) => onAttachFiles(files) : undefined}
        onPaste={(event) => {
          const text = event.clipboardData?.getData('text/plain') || '';
          if (text && onAttachText?.(text)) event.preventDefault();
        }}
        prefix={props.prefix !== undefined ? props.prefix : renderPrefix}
        header={props.header !== undefined ? props.header : (
          <AttachmentsBar
            attachments={attachments}
            onRemove={onRemoveAttachment}
            error={attachError}
          />
        )}
        suffix={props.suffix !== undefined ? props.suffix : renderSuffix}
      />
    </div>
  );
}

import { Children, cloneElement, isValidElement, useRef, useState } from 'react';
import { Sender } from '@ant-design/x';
import { Alert, Button } from 'antd';
import { ArrowUpOutlined, BorderOutlined, ClockCircleOutlined, CloseOutlined, PaperClipOutlined } from '@ant-design/icons';
import { EditButton, useCanEdit } from '../ui/permissions.jsx';
import { COARSE_POINTER_QUERY, NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import { IMAGE_ACCEPT } from './attachments.js';
import { computeMobileMaxRows } from './useDraftStorage.js';
import { safeImageSrc } from '../ui/imageSrc.js';
import { ImageLightbox } from '../ui/imageLightbox.jsx';

// Shared by the Agent page and embedded project conversations.
//
// Desktop (fine pointer & >=768px): Enter submits/steers, Shift+Enter inserts newline,
// Tab queues while busy (wired by useTuiComposerKeys).
// Mobile (narrow screen or coarse pointer): Enter inserts newline to avoid
// accidental half-sentence sends on virtual keyboards; tapping the Send button
// submits or steers. Attachment trigger sits right inside the submit button group.
const SEND_BUTTON_CLASS = 'oc-chat-send-btn';
export const DEFAULT_DESKTOP_PLACEHOLDER = '输入提示词，Enter 发送，Shift+Enter 换行';
export const DEFAULT_MOBILE_PLACEHOLDER = '输入任务或 / 命令…';

function withSendClass(actionNode, { components, forceSend, disableSend }) {
  if (!isValidElement(actionNode)) return actionNode;
  const children = Children.map(actionNode.props.children, (child) => {
    if (!isValidElement(child)) return child;
    const isSend = Boolean(components && child.type === components.SendButton);
    const extra = {};
    if (isSend && disableSend) {
      extra.disabled = true;
    } else if (isSend && forceSend) {
      extra.disabled = false;
    }
    return cloneElement(child, {
      ...extra,
      className: [SEND_BUTTON_CLASS, child.props.className].filter(Boolean).join(' '),
    });
  });
  return cloneElement(actionNode, {}, children);
}

function AttachmentsBar({ attachments, onRemove, error, hint, processing, onPreview }) {
  if (!(attachments && attachments.length) && !error && !hint && !processing) return null;
  return (
    <div className="oc-chat-attachments" aria-label="待发送图片">
      {(attachments || []).map((item) => (
        <span key={item.id} className="oc-chat-attachment">
          <img
            src={safeImageSrc(item.dataUrl) || undefined}
            alt={item.name}
            style={{ cursor: 'zoom-in' }}
            onClick={() => onPreview?.(item)}
          />
          <button
            type="button"
            className="oc-chat-attachment-remove"
            aria-label={`移除图片 ${item.name}`}
            onClick={(e) => { e.stopPropagation(); onRemove?.(item.id); }}
          >
            <CloseOutlined aria-hidden />
          </button>
        </span>
      ))}
      {processing ? <span className="oc-chat-attachment-hint" role="status">正在处理图片…</span> : null}
      {!processing && hint ? <span className="oc-chat-attachment-hint" role="status">{hint}</span> : null}
      {error ? <span className="oc-chat-attachment-error" role="alert">{error}</span> : null}
    </div>
  );
}

export function ConversationInput({
  onQueue: _unusedOnQueue,
  queueHotkey: _unusedQueueHotkey,
  onKeyDown,
  attachments,
  onAttachFiles,
  onAttachText,
  onRemoveAttachment,
  attachError,
  attachHint,
  attachProcessing = false,
  viewportHeight,
  submitting = false,
  mobilePlaceholder,
  showPromptGlyph = false,
  promptTone = 'act',
  ...props
}) {
  const canEdit = useCanEdit();
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const coarse = useMediaQuery(COARSE_POINTER_QUERY);
  const mobileInput = narrow || coarse;

  const fileRef = useRef(null);
  const submitLockRef = useRef(false);
  const [dropActive, setDropActive] = useState(false);
  const [previewItem, setPreviewItem] = useState(null);

  if (!canEdit) return <Alert type="info" title="只读模式：可以查看对话和执行过程。" />;

  const imageCount = attachments?.length || 0;
  const hasText = !!String(props.value || '').trim();
  const locked = Boolean(submitting);

  const safeSubmit = (...args) => {
    if (props.disabled || locked || submitLockRef.current) return;
    submitLockRef.current = true;
    Promise.resolve(props.onSubmit?.(...args)).finally(() => {
      submitLockRef.current = false;
    });
  };

  const handleKeyDown = (event) => {
    onKeyDown?.(event);
    if (event.defaultPrevented) return false;
    // Mobile: Enter inserts newline by default; never triggers send.
    if (mobileInput && event.key === 'Enter') {
      return undefined;
    }
    // Desktop image-only Enter: Sender refuses to submit empty text, so the wrapper
    // dispatches the send itself and returns false to veto Sender's own path.
    if (event.key === 'Enter' && !event.shiftKey && !event.ctrlKey && !event.altKey
      && !event.metaKey && !event.nativeEvent.isComposing && imageCount > 0 && !hasText
      && !props.disabled && !props.loading && !locked) {
      event.preventDefault();
      safeSubmit('', 'steer');
      return false;
    }
    return undefined;
  };

  const attachTrigger = onAttachFiles ? (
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
        type="text"
        aria-label="添加图片"
        title="添加图片（PNG / JPEG / WebP / GIF，最多 6 张，单张 4 MiB）"
        className={`oc-chat-attach-btn${imageCount > 0 ? ' oc-chat-attach-btn--has-items' : ''}`}
        size="small"
        disabled={props.disabled || locked}
        icon={<PaperClipOutlined aria-hidden />}
        onClick={() => fileRef.current?.click()}
      >
        {imageCount > 0 ? <span className="oc-chat-attach-count">{imageCount}</span> : null}
      </EditButton>
    </>
  ) : null;

  // Unified right-side submit capsule: attachment trigger sits right next to
  // the submit/interrupt button. While busy with non-empty input, offer both
  // stop and immediate steer-send (essential for touch users without Enter-send).
  const renderSuffix = (actionNode, info) => {
    const busyWithDraft = Boolean(props.loading && (hasText || imageCount > 0));
    const submitPart = busyWithDraft ? (
      <>
        {props.onCancel ? (
          <Button
            type="text"
            danger
            size="small"
            shape="circle"
            className="oc-chat-stop-btn"
            aria-label="中断执行"
            title="中断当前执行（双击 Esc 或 /stop）"
            icon={<BorderOutlined aria-hidden />}
            onClick={() => props.onCancel?.()}
          />
        ) : null}
        {mobileInput ? (
          <Button
            type="default"
            size="small"
            shape="circle"
            className="oc-chat-queue-btn"
            aria-label="排队发送"
            title="加入队列，待当前回合结束后自动执行"
            disabled={props.disabled || locked}
            icon={<ClockCircleOutlined aria-hidden />}
            onClick={() => safeSubmit(props.value, 'queue')}
          />
        ) : null}
        <Button
          type="primary"
          size="small"
          shape="circle"
          className={SEND_BUTTON_CLASS}
          aria-label="追加发送"
          title="运行中追加转向指令（Enter）"
          disabled={props.disabled || locked}
          icon={<ArrowUpOutlined aria-hidden />}
          onClick={() => safeSubmit(props.value, 'steer')}
        />
      </>
    ) : withSendClass(actionNode, {
      components: info?.components,
      forceSend: imageCount > 0 && !props.disabled && !locked,
      disableSend: locked,
    });

    return (
      <span className="oc-composer-submit-group">
        {attachTrigger}
        {submitPart}
      </span>
    );
  };

  const renderPrefix = showPromptGlyph ? (
    <span
      className={`oc-composer-prompt oc-composer-prompt--${promptTone}${props.disabled ? ' oc-composer-prompt--disabled' : ''}`}
      aria-hidden="true"
    >
      ❯
    </span>
  ) : null;

  const dragProps = onAttachFiles
    ? {
      onDragOver: (event) => {
        if (!event.dataTransfer?.types?.includes('Files')) return;
        event.preventDefault();
        setDropActive(true);
      },
      onDragLeave: (event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) setDropActive(false);
      },
      onDrop: (event) => {
        setDropActive(false);
        const files = event.dataTransfer?.files;
        if (!files || !files.length) return;
        event.preventDefault();
        onAttachFiles(files);
      },
    }
    : {};

  const handlePaste = onAttachText
    ? (event) => {
      const text = event.clipboardData?.getData?.('text/plain');
      if (text && onAttachText(text)) event.preventDefault();
    }
    : undefined;

  const resolvedPlaceholder = mobileInput
    ? (mobilePlaceholder || (props.placeholder === DEFAULT_DESKTOP_PLACEHOLDER || !props.placeholder ? DEFAULT_MOBILE_PLACEHOLDER : props.placeholder))
    : props.placeholder;

  const resolvedAutoSize = props.autoSize || (
    mobileInput
      ? { minRows: 1, maxRows: computeMobileMaxRows(viewportHeight) }
      : { minRows: 1, maxRows: 6 }
  );

  const rootClass = [
    'oc-composer-shell',
    showPromptGlyph ? `oc-composer-shell--${promptTone}` : '',
    mobileInput ? 'oc-composer-mobile' : '',
    dropActive ? 'oc-chat-drop-active' : '',
  ].filter(Boolean).join(' ');

  return (
    <div {...dragProps} className={rootClass}>
      <Sender
        {...props}
        placeholder={resolvedPlaceholder}
        submitType={mobileInput ? false : (props.submitType || 'enter')}
        autoSize={resolvedAutoSize}
        onSubmit={safeSubmit}
        header={<AttachmentsBar attachments={attachments} onRemove={onRemoveAttachment} error={attachError} hint={attachHint} processing={attachProcessing} onPreview={setPreviewItem} />}
        prefix={props.prefix !== undefined ? props.prefix : renderPrefix}
        onKeyDown={handleKeyDown}
        onPaste={handlePaste}
        onPasteFile={onAttachFiles ? (files) => onAttachFiles(files) : undefined}
        suffix={props.suffix !== undefined ? props.suffix : renderSuffix}
      />
      <ImageLightbox
        open={Boolean(previewItem)}
        src={previewItem && previewItem.dataUrl}
        alt={(previewItem && previewItem.name) || '待发送图片'}
        onClose={() => setPreviewItem(null)}
      />
    </div>
  );
}

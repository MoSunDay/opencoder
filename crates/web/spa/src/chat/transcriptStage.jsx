// chat/transcriptStage.jsx — 转录滚动舞台、欢迎空态、连接态提示条、TUI 底边消耗统计与回底悬浮按钮（纯函数 + memo，无 class）。
import { memo, useCallback, useMemo } from 'react';
import { Spin } from 'antd';
import { ArrowDownOutlined } from '@ant-design/icons';
import { TranscriptView } from '../transcript.jsx';
import { StreamingSay, TurnLiveRegion } from '../stepsBlock.jsx';
import { countSubagents } from '../transcript/tuiMetrics.js';
import { TranscriptFooterBar } from './transcriptFooterBar.jsx';

export const StreamLinkBar = memo(function StreamLinkBar({ status, onRetry }) {
  if (status !== 'reconnecting' && status !== 'synced' && status !== 'offline') return null;
  if (status === 'offline') {
    return (
      <div className="oc-stream-link-bar oc-stream-link-bar--offline" role="status" aria-live="assertive">
        <span className="oc-stream-link-dot" aria-hidden="true" />
        <button
          type="button"
          className="oc-stream-link-retry"
          onClick={onRetry}
        >
          网络已断开，点击重试
        </button>
      </div>
    );
  }
  const synced = status === 'synced';
  return (
    <div
      className={`oc-stream-link-bar ${synced ? 'oc-stream-link-bar--synced' : 'oc-stream-link-bar--reconnecting'}`}
      role="status"
      aria-live="polite"
    >
      <span className="oc-stream-link-dot" aria-hidden="true" />
      <span>{synced ? '已同步最新进度' : '重连中…'}</span>
    </div>
  );
});

export const ScrollToBottomFab = memo(function ScrollToBottomFab({ visible, hasUnread, onClick }) {
  if (!visible) return null;
  return (
    <button
      type="button"
      className={`oc-scroll-bottom-fab${hasUnread ? ' oc-scroll-bottom-fab--unread' : ''}`}
      aria-label={hasUnread ? '有新消息，回到底部' : '回到底部'}
      onClick={onClick}
    >
      {hasUnread ? <span className="oc-scroll-fab-dot" aria-hidden="true" /> : null}
      <ArrowDownOutlined aria-hidden="true" />
      <span>{hasUnread ? '新消息' : '回到底部'}</span>
    </button>
  );
});

export const TranscriptStage = memo(function TranscriptStage({
  scrollRef,
  contentRef,
  autoStick,
  kbLink,
  connecting,
  busy = false,
  stream,
  sayStreaming,
  dialogSel,
  onNotice,
  onOpenBg,
  streamLink = 'idle',
  onRetryConnection,
  renderEmpty,
  showFooter = true,
}) {
  const handleScroll = useCallback((e) => {
    autoStick.onScroll(e);
    kbLink.onTranscriptScroll(e);
  }, [autoStick, kbLink]);

  const scrollBottomSmooth = useCallback(() => {
    autoStick.scrollToBottom({ smooth: true });
  }, [autoStick]);

  const hasContent = (stream.turns && stream.turns.length > 0)
    || Boolean(stream.error)
    || Boolean(stream.pendingSay && stream.pendingSay.trim());
  const showCustomEmpty = Boolean(!hasContent && !connecting && renderEmpty);
  const subs = useMemo(() => countSubagents(stream.turns), [stream.turns]);

  return (
    <div className="oc-chat-transcript-stage">
      <StreamLinkBar status={streamLink} onRetry={onRetryConnection} />
      <div
        ref={scrollRef}
        className={`oc-chat-transcript${autoStick.showFab ? ' oc-chat-transcript--with-fab' : ''}${showCustomEmpty ? ' oc-chat-transcript--empty' : ''}`}
        onScroll={handleScroll}
        onTouchStart={kbLink.onTranscriptTouchStart}
        onTouchEnd={kbLink.onTranscriptTouchEnd}
        onClick={kbLink.onTranscriptClick}
      >
        <div ref={contentRef} className="oc-chat-transcript-inner">
          {showCustomEmpty ? renderEmpty() : (
            <Spin spinning={connecting} description="等待首个事件…">
              <TranscriptView
                turns={stream.turns}
                usage={stream.usage}
                status={stream.status}
                error={stream.error}
                sayStreaming={sayStreaming}
                autoScroll={false}
                showUsageFooter={false}
                emptyText={dialogSel ? '该对话暂无消息，输入提示词开始' : '选中节点后输入提示词，即新建对话'}
                sessionId={dialogSel}
                onNotice={onNotice}
                onOpenBg={onOpenBg}
              />
            </Spin>
          )}
          <StreamingSay text={stream.pendingSay} />
          <TurnLiveRegion turns={stream.turns} sayStreaming={sayStreaming} />
        </div>
      </div>

      <ScrollToBottomFab
        visible={autoStick.showFab}
        hasUnread={autoStick.hasUnreadBelow}
        onClick={scrollBottomSmooth}
      />

      {showFooter ? (
        <TranscriptFooterBar
          tokensTotal={stream.tokensTotal || 0}
          busy={busy}
          roundStartedAt={stream.roundStartedAt}
          frozenRoundMs={stream.frozenRoundMs || 0}
          turnStartedAt={stream.turnStartedAt}
          lastTurnMs={stream.lastTurnMs || 0}
          subagentDone={subs.done}
          subagentTotal={subs.total}
          followLocked={autoStick.locked}
          hasUnreadBelow={autoStick.hasUnreadBelow}
          showFab={autoStick.showFab}
          onScrollToBottom={scrollBottomSmooth}
        />
      ) : null}
    </div>
  );
});

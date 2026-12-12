// chat/transcriptStage.jsx — 转录滚动舞台与「回到底部 / 新消息」悬浮按钮（纯函数组件，无 class）。
import { Spin } from 'antd';
import { ArrowDownOutlined } from '@ant-design/icons';
import { TranscriptView } from '../transcript.jsx';
import { StreamingSay, TurnLiveRegion } from '../stepsBlock.jsx';

export function ScrollToBottomFab({ visible, hasUnread, onClick }) {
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
}

export function TranscriptStage({
  scrollRef,
  autoStick,
  kbLink,
  connecting,
  stream,
  sayStreaming,
  dialogSel,
  onNotice,
}) {
  const handleScroll = (e) => {
    autoStick.onScroll(e);
    kbLink.onTranscriptScroll(e);
  };

  return (
    <div className="oc-chat-transcript-stage">
      <div
        ref={scrollRef}
        className={`oc-chat-transcript${autoStick.showFab ? ' oc-chat-transcript--with-fab' : ''}`}
        onScroll={handleScroll}
        onTouchStart={kbLink.onTranscriptTouchStart}
        onTouchEnd={kbLink.onTranscriptTouchEnd}
        onClick={kbLink.onTranscriptClick}
        style={{ flex: 1, minHeight: 0, overflow: 'auto', border: '1px solid var(--oc-border)', borderRadius: 10, padding: '12px 16px' }}
      >
        <Spin spinning={connecting} description="等待首个事件…">
          <TranscriptView
            turns={stream.turns}
            usage={stream.usage}
            status={stream.status}
            error={stream.error}
            sayStreaming={sayStreaming}
            autoScroll={autoStick.locked}
            emptyText={dialogSel ? '该对话暂无消息，输入提示词开始' : '选中节点后输入提示词，即新建对话'}
            sessionId={dialogSel}
            onNotice={onNotice}
          />
        </Spin>
        <StreamingSay text={stream.pendingSay} />
        <TurnLiveRegion turns={stream.turns} sayStreaming={sayStreaming} />
      </div>

      <ScrollToBottomFab
        visible={autoStick.showFab}
        hasUnread={autoStick.hasUnreadBelow}
        onClick={() => autoStick.scrollToBottom({ smooth: true })}
      />
    </div>
  );
}

// chat/transcriptFooterBar.jsx — 对齐 TUI 信息展示区底边角标（[tok cost] · [call cost] · [turn] · [sub] + 跟随状态）。
// 参考 crates/tui/src/theme.rs::rounded_block_line_tok 与 crates/tui/src/app_display.rs::display_tail_ms（纯函数无 class）。
import { memo } from 'react';
import { Tooltip } from 'antd';
import { MONO_VAR } from '../ui/mono.js';
import { ElapsedDuration } from '../ui/elapsedDuration.jsx';
import { formatTokensCostM } from '../transcript/tuiMetrics.js';

export const TranscriptFooterBar = memo(function TranscriptFooterBar({
  tokensTotal = 0,
  busy = false,
  roundStartedAt = null,
  frozenRoundMs = 0,
  turnStartedAt = null,
  lastTurnMs = 0,
  subagentDone = 0,
  subagentTotal = 0,
  followLocked = true,
  hasUnreadBelow = false,
  showFab = false,
  onScrollToBottom,
}) {
  const tokText = formatTokensCostM(tokensTotal);
  const showCallCost = Boolean(
    (busy && roundStartedAt != null)
    || (busy && frozenRoundMs > 0),
  );
  const showTurnCost = Boolean(
    (busy && turnStartedAt != null)
    || (!busy && lastTurnMs >= 1000),
  );
  const exactTokTitle = tokensTotal > 0
    ? `本会话累计消耗 ${tokensTotal.toLocaleString()} tokens`
    : '本会话尚无 token 消耗记录';

  return (
    <div className="oc-tui-transcript-footer" style={{ fontFamily: MONO_VAR }} aria-label="会话消耗统计">
      <span className="oc-tui-transcript-footer-left">
        <Tooltip title={exactTokTitle}>
          <span className="oc-tui-cost-chip">[tok cost {tokText}]</span>
        </Tooltip>
        {showCallCost ? (
          <>
            <span className="oc-tui-sep" aria-hidden="true">·</span>
            <Tooltip title="当前 / 最近一次 LLM 请求耗时">
              <span className="oc-tui-cost-chip">
                [call cost{' '}
                <ElapsedDuration
                  running={busy && roundStartedAt != null}
                  startedAt={roundStartedAt}
                  frozenMs={frozenRoundMs}
                />]
              </span>
            </Tooltip>
          </>
        ) : null}
        {showTurnCost ? (
          <>
            <span className="oc-tui-sep" aria-hidden="true">·</span>
            <Tooltip title="当前 / 最近一次 Turn 总耗时">
              <span className={`oc-tui-cost-chip${busy ? '' : ' oc-tui-cost-chip--muted'}`}>
                [turn{' '}
                <ElapsedDuration
                  running={busy && turnStartedAt != null}
                  startedAt={turnStartedAt}
                  frozenMs={lastTurnMs}
                />]
              </span>
            </Tooltip>
          </>
        ) : null}
        {subagentTotal > 0 ? (
          <>
            <span className="oc-tui-sep" aria-hidden="true">·</span>
            <span className="oc-tui-cost-chip">[sub {subagentDone}/{subagentTotal}]</span>
          </>
        ) : null}
      </span>

      <span className="oc-tui-transcript-footer-right">
        {showFab ? (
          <button
            type="button"
            className={`oc-tui-follow-btn${hasUnreadBelow ? ' oc-tui-follow-btn--unread' : ''}`}
            onClick={onScrollToBottom}
          >
            {hasUnreadBelow ? '↓ 新消息' : '↓ 回到底部'}
          </button>
        ) : busy && followLocked ? (
          <span className="oc-tui-follow-live">跟随中…</span>
        ) : null}
      </span>
    </div>
  );
});

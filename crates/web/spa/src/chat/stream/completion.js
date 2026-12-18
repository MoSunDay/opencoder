import { carrySubagentLive, ensurePendingEcho, snapshotTurns, usageFromMessages } from '../../reduce.js';
import { lastTurnDurationFromMessages, tokensTotalFromMessages } from '../../transcript/tuiMetrics.js';

// A fleet stream can finish without a session-level done/error event (for
// example, initialization failed before the runner started). Read the
// execution outcome as well as the persisted transcript before releasing it.
// `subagents` (OPTIONAL — the session's task records, useTranscriptStream.js
// subagentTasksOf) threads into the snapshot rebuild exactly like the done
// reload: without it every 🤖 block of the streamed transcript would collapse
// into flat `task` rows the moment the completion landed. The live fold state
// of a block (events / usage) travels across through carrySubagentLive.
export function completionState(previous, detail, snapshot, subagents, bgShells) {
  const status = detail?.execution?.status;
  const error = detail?.error || ({ error: '执行失败，未返回错误详情', cancelled: '执行已取消', interrupted: '执行已中断' }[status] || null);
  const messages = snapshot?.messages || [];
  const rebuilt = messages.length ? snapshotTurns(messages, snapshot.meta, subagents, bgShells) : null;
  return {
    ...previous,
    status: error ? 'error' : 'done',
    error,
    // Same rebuild contract as reloadAfterDone: a compacted snapshot never
    // re-pushes the in-flight echo (it sits inside the summary), and the
    // live 🤖 blocks keep their folded child events.
    turns: rebuilt
      ? carrySubagentLive(ensurePendingEcho(rebuilt.turns, previous.pendingEcho, { dropEcho: rebuilt.compactedPrompt }), previous.turns)
      : previous.turns,
    usage: messages.length ? usageFromMessages(messages, snapshot?.meta) : previous.usage,
    tokensTotal: messages.length
      ? tokensTotalFromMessages(messages, subagents, previous.tokensTotal || 0)
      : (previous.tokensTotal || 0),
    roundStartedAt: null,
    frozenRoundMs: null,
    turnStartedAt: null,
    lastTurnMs: (messages.length ? lastTurnDurationFromMessages(messages) : 0) || previous.lastTurnMs || null,
    pendingEcho: null,
  };
}

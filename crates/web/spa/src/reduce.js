// reduce.js — pure transcript state reducers. No React, no fetch, no DOM:
// vitest exercises them directly. Two entry points:
//   * turnsFromMessages(messages, subagents?) — flatten a GET /api/sessions/:id
//     snapshot (Message { role, blocks: ContentBlock[] }) into render turns;
//     with the session's subagent task records (optional) the `task` calls
//     come back as foldable 🤖 blocks (reduce/snapshot.js);
//   * reduceFrame(state, frame, nowMs) — fold one SSE frame into the live
//     stream state. Both return NEW state objects (no mutation).
// The snapshot half (store replay, compaction fold, resync rebuild, the
// shared value/state primitives) lives in reduce/snapshot.js and is
// re-exported here so every caller keeps this ONE import path.

import { safeImagesOf } from './ui/imageSrc.js';
import {
  absorbSegmentThinking,
  appendStepCall,
  appendThinkDelta,
  backfillStepsCall,
  clearSayStreaming,
  closeOpenText,
  flushPendingThink,
  settleTurnProgress,
} from './steps/reducer.js';
import {
  ensurePendingEcho,
  findOpenTool,
  foldedMessages,
  fmtValue,
  num,
  resyncState,
  snapshotTurns,
  turnsFromMessages,
  usageFromMessages,
} from './reduce/snapshot.js';

export {
  COMPACTION_SUMMARY_PREFIX,
  compactionSummaryOf,
  ensurePendingEcho,
  foldedMessages,
  emptyStream,
  resyncState,
  snapshotTurns,
  turnsFromMessages,
  usageFromMessages,
} from './reduce/snapshot.js';

/// Payload of text/reasoning deltas: the server (runner/event.rs) uses `text`;
/// node worker uploads may carry `delta` (node_protocol.rs) — accept both.
export function deltaTextOf(data) {
  const d = data || {};
  const v = d.text !== undefined ? d.text : d.delta;
  return typeof v === 'string' ? v : '';
}

/// A `subagent_child` frame's `event` field is the nested SessionEvent in
/// serde's externally tagged form (`{"TextDelta": "..."}`), NOT the SSE wire
/// form (`{event: 'text_delta', data: {...}}`). Convert: PascalCase variant →
/// snake_case event name; newtype string payloads (TextDelta / Status /
/// Error / CompactionDelta / ReasoningDelta) wrap into the `{text}` /
/// `{error}` object shape the SSE payloads use, so reduceFrame can fold them
/// unchanged. Returns null for anything unrecognizable.
export function nestedEventOf(raw) {
  if (typeof raw === 'string' && ['LlmAttemptReset', 'LlmRoundEnd', 'Done'].includes(raw)) {
    return { event: raw.replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase(), data: {} };
  }
  if (!raw || typeof raw !== 'object') {
    return null;
  }
  const keys = Object.keys(raw);
  if (keys.length !== 1) {
    return null;
  }
  const event = keys[0].replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase();
  // Newtype string variants wrap into the field name their SSE payload uses.
  const stringField = {
    text_delta: 'text', reasoning_delta: 'text', compaction_delta: 'text',
    status: 'status', error: 'error',
  }[event];
  const payload = stringField && typeof raw[keys[0]] === 'string'
    ? { [stringField]: raw[keys[0]] }
    : raw[keys[0]];
  return { event, data: payload || {} };
}

/// Index of the open subagent turn for tool-call `id` (last match wins — ids
/// are unique per run, but a resumed transcript replays them in order).
function subagentIndex(turns, id) {
  if (!id) {
    return -1;
  }
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i].kind === 'subagent' && turns[i].id === id) {
      return i;
    }
  }
  return -1;
}

function bgShellIndex(turns, id) {
  if (!id) return -1;
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i] && turns[i].kind === 'bg_shell' && turns[i].id === id) {
      return i;
    }
  }
  return -1;
}

function reconcileOrphanedBgShells(turns, nowMs) {
  let out = null;
  for (let i = 0; i < turns.length; i += 1) {
    const t = turns[i];
    if (t && t.kind === 'bg_shell' && t.status === 'running') {
      out ||= turns.slice();
      out[i] = {
        ...t,
        status: 'cancelled',
        ok: false,
        cancelled: true,
        summary: t.summary || '(interrupted)',
        completedAt: nowMs,
      };
    }
  }
  return out || turns;
}

function withTurns(state, turns) {
  return { ...state, turns };
}

// Terminal/boundary settle: freeze the ladder's progress AND retire every
// Say-row running hint (sayStreaming) so no run outlives the sub-turn —
// done, error, interrupted, transcript_reset and queue/steer user echoes
// all end the currently-streaming Say for good.
function settleTerminal(turns) {
  return clearSayStreaming(settleTurnProgress(turns));
}

function appendDelta(state, kind, text) {
  if (!text) {
    return state;
  }
  const turns = state.turns.slice();
  const last = turns[turns.length - 1];
  if (last && last.kind === kind && last.role === 'assistant' && (kind === 'think' || last.open)) {
    turns[turns.length - 1] = { ...last, text: (last.text || '') + text };
  } else {
    turns.push(kind === 'think'
      ? { kind: 'think', role: 'assistant', text }
      : { kind: 'text', role: 'assistant', text, open: true });
  }
  return withTurns(state, turns);
}

// LAND the streaming Say (TUI live-region parity): while chunks arrived they
// only accumulated in `pendingSay`; the next boundary (round end / next tool
// or thinking activity / terminal settle / new input) seals the sub-turn, so
// the ladder settles AND the FULL text lands in the transcript together, in
// ONE shot, via exactly the old text_delta turn-effects (settleTurnProgress
// then appendDelta — same append path). The landed Say is COMPLETE, not
// streaming: markSayStreaming is deliberately NOT called (TUI parity — the
// Say-row running hint never displays post-landing). Pure; no pending Say →
// the input state is returned unchanged.
function flushPendingSay(state) {
  if (!state.pendingSay) {
    return state;
  }
  const settled = withTurns(state, settleTurnProgress(state.turns));
  const next = appendDelta(settled, 'text', state.pendingSay);
  return { ...next, turns: closeOpenText(next.turns), pendingSay: '' };
}

// Turn/Step transforms are isolated in `steps/reducer.js` and shared by
// snapshot replay plus live SSE folding.

function usageOf(data) {
  const d = data || {};
  const input = num(d.input_tokens) || 0;
  const output = num(d.output_tokens) || 0;
  const total = num(d.total_tokens) || input + output;
  const window = num(d.context_window) || num(d.context_window_tokens) || num(d.max_context_tokens);
  return { input, output, total, contextWindow: window };
}

/// Fold one SSE frame ({event, data}) into the stream state. `nowMs` is
/// injected (purity): tool duration falls back to arrival-time delta when the
/// frames carry no duration field (none do today — verified in runner/event.rs).
/// Fold one frame into the stream state with the applySeq watermark guard
/// (round-2 #5 resync dedup): a frame that carries a persisted seq at/below
/// `state.applySeq` is already reflected in `turns` — either folded on an
/// earlier connection or covered by a snapshot rebuild — and is dropped
/// verbatim (a replay overlap used to double text, synthesize orphan tool
/// rows and re-push echo turns). Frames without a seq (live broadcasts are
/// emitted before the async event flusher persists them, so they can never
/// carry one) always fold; folding a seq'd frame advances the watermark.
export function reduceFrame(state, frame, nowMs) {
  const seq = frame && Number.isFinite(frame.seq) ? frame.seq : null;
  if (seq !== null && state.applySeq !== null && state.applySeq !== undefined && seq <= state.applySeq) {
    return state;
  }
  const next = foldFrame(state, frame, nowMs);
  return seq === null ? next : { ...next, applySeq: seq };
}

function foldFrame(state, frame, nowMs) {
  const event = frame && frame.event;
  const data = (frame && frame.data) || {};
  switch (event) {
    case 'llm_round_start': {
      // Flush the pending Say FIRST: the round boundary seals the previous
      // sub-turn, so its Say lands BEFORE the snapshot is taken — a later
      // attempt_reset rolls back to a state that already owns the sealed Say.
      const flushed = flushPendingSay(state);
      const started = num(data.started_at_ms);
      const anchor = started !== null && started > 0 ? started : nowMs;
      return {
        ...flushed,
        attemptTurns: flushed.turns,
        roundStartedAt: anchor,
        frozenRoundMs: null,
        turnStartedAt: flushed.turnStartedAt != null ? flushed.turnStartedAt : anchor,
      };
    }
    case 'llm_round_end': {
      // Round end seals the sub-turn: the streaming Say lands now (TUI
      // parity — a Say reaches the transcript when its round ends).
      const flushed = flushPendingSay(state);
      const frozen = state.roundStartedAt != null
        ? Math.max(0, nowMs - state.roundStartedAt)
        : state.frozenRoundMs;
      return {
        ...flushed,
        attemptTurns: null,
        roundStartedAt: null,
        frozenRoundMs: frozen,
      };
    }
    case 'llm_attempt_reset': {
      // Restore the round-start snapshot AND drop the discarded attempt's
      // partial Say: it streamed only as the StreamingSay preview above the
      // live region, so it vanishes with the attempt instead of ever landing
      // in the transcript.
      const restored = state.attemptTurns
        ? { ...state, turns: state.attemptTurns, error: null }
        : state;
      return restored.pendingSay ? { ...restored, pendingSay: '' } : restored;
    }
    case 'text_delta': {
      const text = deltaTextOf(data);
      if (!text) {
        return state;
      }
      // STREAMING Say (TUI live-region parity): a Say is NOT transcript
      // content while it streams — the chunk accumulates in `pendingSay`
      // (rendered by StreamingSay above the turn live region, never inside
      // it) and the turn array is left untouched. Order invariant
      // (reduce.order.test.js): the ladder settles and the Say lands
      // TOGETHER at FLUSH time (the next round end / tool or thinking
      // activity / terminal settle / new input — see
      // flushPendingSay), not per-chunk: settleTurnProgress runs once, then
      // appendDelta appends/extends the FULL Say.
      const nextRoundStart = state.roundStartedAt != null ? state.roundStartedAt : nowMs;
      const nextTurnStart = state.turnStartedAt != null ? state.turnStartedAt : nowMs;
      return {
        ...state,
        pendingSay: (state.pendingSay || '') + text,
        roundStartedAt: nextRoundStart,
        turnStartedAt: nextTurnStart,
      };
    }
    case 'reasoning_delta': {
      // Streams straight into the steps ladder (think-only step) — a
      // top-level think turn no longer exists on the live path. The pending
      // Say lands FIRST: the next ladder's thinking is the boundary that
      // seals the previous sub-turn.
      const text = deltaTextOf(data);
      if (!text) {
        return state;
      }
      const flushed = flushPendingSay(state);
      const nextRoundStart = flushed.roundStartedAt != null ? flushed.roundStartedAt : nowMs;
      const nextTurnStart = flushed.turnStartedAt != null ? flushed.turnStartedAt : nowMs;
      return withTurns(
        { ...flushed, roundStartedAt: nextRoundStart, turnStartedAt: nextTurnStart },
        appendThinkDelta(flushed.turns, text),
      );
    }
    case 'tool_start':
    case 'tool_update': {
      // Tool activity seals the sub-turn: its streaming Say lands before the
      // call joins (or opens) the ladder.
      const flushed = flushPendingSay(state);
      const turns = closeOpenText(flushed.turns.slice());
      const call = {
        kind: 'tool',
        role: 'assistant',
        id: data.id || data.tool_use_id || null,
        name: data.name || 'tool',
        input: fmtValue(data.input),
        output: null,
        isError: false,
        durationMs: num(data.duration_ms) || num(data.duration),
        startedAt: nowMs,
      };
      if (data.name === 'task') {
        // Subagent handle: keeps TODAY's flat tool turn — the 🤖 subagent
        // block renders the child; task calls never join a step. The round's
        // pending think run folds into the ladder first (no ToolStart can
        // absorb it behind the flat row).
        const thinkFlushed = flushPendingThink(turns);
        thinkFlushed.push(call);
        return withTurns(flushed, thinkFlushed);
      }
      // Step-ladder fold: any legacy think turn above the last user echo
      // becomes the round's step thinking, then the call joins the ladder
      // the floor-aware helpers locate - the one under the LAST Say when a
      // Say already closed this sub-turn's predecessor (fresh ladder below
      // it), else the turn's own group. Only a later Thinking run opens the
      // next Step.
      const thinking = absorbSegmentThinking(turns);
      appendStepCall(turns, thinking, call, true);
      return withTurns(flushed, turns);
    }
    case 'tool_end': {
      const out = fmtValue(data.output !== undefined ? data.output : data.content);
      const isErr = !!data.is_error;
      const dur = num(data.duration_ms) || num(data.duration);
      const id = data.id || data.tool_use_id || null;
      const images = safeImagesOf(data.images);
      const imgField = images.length ? { images } : null;
      const turns = state.turns.slice();
      if (data.name === 'task') {
        // Subagent handle: legacy flat backfill, verbatim.
        const idx = findOpenTool(turns, id);
        if (idx >= 0) {
          const t = turns[idx];
          turns[idx] = {
            ...t,
            name: t.name === 'result' ? (data.name || t.name) : t.name,
            output: out,
            isError: isErr || t.isError,
            durationMs: dur || (t.startedAt ? Math.max(0, nowMs - t.startedAt) : null),
            ...(imgField || {}),
          };
        } else {
          turns.push({ kind: 'tool', role: 'assistant', id, name: data.name || 'result', input: null, output: out, isError: isErr, durationMs: dur, ...(imgField || {}) });
        }
        return withTurns(state, turns);
      }
      if (backfillStepsCall(turns, id, (c) => ({
        ...c,
        output: out,
        isError: isErr || c.isError,
        durationMs: dur || (c.startedAt ? Math.max(0, nowMs - c.startedAt) : null),
        ...(imgField || {}),
      }))) {
        return withTurns(state, turns);
      }
      // Orphan end (lost start): synthesize a FINISHED call so the output is
      // kept, folded into the trailing group when one exists — the same fold
      // replay's coalesce applies to adjacent groups.
      appendStepCall(turns, '', {
        kind: 'tool', role: 'assistant', id,
        name: data.name || 'result', input: null,
        output: out, isError: isErr, durationMs: dur ?? 0,
        ...(imgField || {}),
      });
      return withTurns(state, turns);
    }
    case 'llm_usage': {
      const next = usageOf(data);
      if (!(next.total > 0)) return state;
      return {
        ...state,
        usage: next,
        tokensTotal: (state.tokensTotal || 0) + next.total,
      };
    }
    // Sidecar cost channel (session runner/sidecar.rs): TUI chat.rs parity —
    // joins session-lifetime `[tok cost]` (`tokensTotal`) while leaving parent
    // `usage` (`ctx`) untouched.
    case 'sidecar_usage': {
      const next = usageOf(data);
      if (!(next.total > 0)) return state;
      return {
        ...state,
        tokensTotal: (state.tokensTotal || 0) + next.total,
      };
    }
    case 'queue_consumed':
    case 'steer_consumed': {
      const text = typeof data.text === 'string' ? data.text : '';
      if (!text) {
        return state;
      }
      // New user input seals the sub-turn: the streaming Say lands FIRST,
      // then the hard segment boundary applies.
      const base = flushPendingSay(state);
      // Hard segment boundary: fold the pre-boundary think run into the
      // ladder before the echo lands (a later tool_start can never cross it).
      const settled = closeOpenText(flushPendingThink(settleTerminal(base.turns)));
      // Optimistic-echo dedup (TUI pending_turn_echo contract): a locally
      // predicted echo (chat.jsx's optimistic flag) and the server's echo
      // frame are the SAME user boundary — when the last turn is that
      // prediction with identical text, fold instead of pushing a second
      // bubble; the flag comes off so the turn is now the authoritative
      // echo. Anything else keeps the plain push below.
      const last = settled.length > 0 ? settled[settled.length - 1] : null;
      if (last && last.kind === 'text' && last.role === 'user'
        && last.text === text && last.optimistic === true) {
        const authoritative = { ...last };
        delete authoritative.optimistic;
        return withTurns({ ...base, pendingEcho: text, turnStartedAt: nowMs },
          settled.slice(0, -1).concat([authoritative]));
      }
      const turns = settled.slice();
      turns.push({ kind: 'text', role: 'user', text });
      // Remember the echo (TUI pending_turn_echo): a mid-run transcript_reset
      // rebuilds from a store snapshot that has not recorded it yet.
      return withTurns({ ...base, pendingEcho: text, turnStartedAt: nowMs }, turns);
    }
    case 'status': {
      const text = typeof data.status === 'string' ? data.status : '';
      // Status is presentation inside the admitted sub-turn. Fold any legacy
      // top-level think run before placing the marker; the canonical steps
      // item stays discoverable across it until a Say or user echo lands.
      // bubbleItems absorbs the row into the adjacent assistant run so a
      // mid-run badge never splits the [steps … say] bubble.
      return withTurns(state, flushPendingThink(state.turns).concat([{ kind: 'sys', text }]));
    }
    case 'compaction': {
      // Finalize the 📝 Compaction block with the complete summary (TUI
      // compaction_block.rs::finalize_compaction). A still-streaming block
      // (compaction_delta) is overwritten in place — its disclosure state is
      // the user's. A snapshot rebuild that already landed (transcript_reset →
      // reloadAfterDone) may have rendered the SAME summary as a replay twin
      // (not necessarily last: continued output can land after it) — keep
      // that one instead of stacking a duplicate. The streaming Say lands
      // first so the sealed sub-turn precedes the block.
      const summary = typeof data.summary === 'string' ? data.summary : 'compacted';
      const base = flushPendingSay(state);
      const turns = closeOpenText(flushPendingThink(base.turns));
      const last = turns[turns.length - 1];
      if (last && last.kind === 'compaction' && last.streaming === true) {
        return withTurns(base, turns.slice(0, -1).concat([{ ...last, text: summary, streaming: false }]));
      }
      const twin = turns.some((t) => t && t.kind === 'compaction' && t.streaming === false && t.text === summary);
      return twin ? base : withTurns(base, turns.concat([{ kind: 'compaction', text: summary, streaming: false }]));
    }
    case 'agent_switched':
    case 'model_switched':
      // No transcript marker (TUI chat.rs parity — ModelSwitch / AgentSwitch
      // only run finalize_assistant): the streaming Say lands, the legacy
      // top-level think run folds into the ladder, and nothing is appended —
      // the pick was announced when it was handed to the runner and the
      // header reads the live value.
      const flushed = flushPendingSay(state);
      return withTurns(flushed, flushPendingThink(flushed.turns));
    case 'subagent_start': {
      // Foldable block per subagent (TUI chat.rs parity), keyed by the
      // tool-call id; `subagent_child` frames fold into it via reduceFrame.
      const turn = {
        kind: 'subagent',
        id: data.id || null,
        name: data.kind || 'subagent',
        prompt: typeof data.prompt === 'string' ? data.prompt : '',
        childSessionId: data.child_session_id || null,
        status: 'running',
        ok: null,
        summary: null,
        events: [],
        usage: null,
        startedAt: nowMs,
      };
      // A new subagent block is a boundary too: the streaming Say lands
      // before the 🤖 row, and closeOpenText below seals it.
      const base = flushPendingSay(state);
      return withTurns(base, closeOpenText(flushPendingThink(base.turns)).concat([turn]));
    }
    case 'subagent_child': {
      const idx = subagentIndex(state.turns, data.id);
      if (idx < 0) {
        return state;
      }
      const nested = nestedEventOf(data.event);
      if (!nested) {
        return state;
      }
      const turns = state.turns.slice();
      const t = turns[idx];
      // The child folds through the same reduceFrame: its own pendingSay
      // rides on the subagent turn so the child's STREAMING Say survives
      // across frames (it lands on the child's own boundary frames).
      const child = reduceFrame(
        { turns: t.events, usage: t.usage, status: t.status, error: null, attemptTurns: t.attemptTurns, pendingSay: t.pendingSay || '' },
        nested,
        nowMs,
      );
      turns[idx] = {
        ...t,
        events: child.turns,
        attemptTurns: child.attemptTurns,
        pendingSay: child.pendingSay || '',
        usage: child.usage || t.usage,
        status: child.status === 'done' || child.status === 'error' ? child.status : t.status,
      };
      const childDeltaTok = nested.event === 'llm_usage' ? usageOf(nested.data).total : 0;
      const nextState = childDeltaTok > 0
        ? { ...state, tokensTotal: (state.tokensTotal || 0) + childDeltaTok }
        : state;
      return withTurns(nextState, turns);
    }
    case 'subagent_end': {
      const idx = subagentIndex(state.turns, data.id);
      if (idx < 0) {
        return state;
      }
      const turns = state.turns.slice();
      // The child's run ends here: land its still-streaming Say into the
      // child transcript (the compact replay never renders a pending Say).
      const sealed = flushPendingSay({
        turns: turns[idx].events,
        pendingSay: turns[idx].pendingSay,
      });
      turns[idx] = {
        ...turns[idx],
        events: sealed.turns,
        pendingSay: sealed.pendingSay || '',
        status: data.cancelled ? 'cancelled' : (data.ok ? 'done' : 'error'),
        ok: !!data.ok && !data.cancelled,
        summary: typeof data.summary === 'string' ? data.summary : null,
      };
      return withTurns(state, turns);
    }
    case 'bg_shell_start': {
      const id = data.id || data.bg_id || null;
      if (!id) return state;
      const base = flushPendingSay(state);
      const settled = closeOpenText(flushPendingThink(base.turns));
      if (bgShellIndex(settled, id) >= 0) {
        return withTurns(base, settled);
      }
      const turn = {
        kind: 'bg_shell',
        id,
        command: typeof data.command === 'string' ? data.command : '',
        workdir: typeof data.workdir === 'string' ? data.workdir : '',
        pid: Number.isFinite(data.pid) ? data.pid : 0,
        status: 'running',
        ok: null,
        cancelled: false,
        exitCode: null,
        summary: null,
        startedAt: Number.isFinite(data.started_at_ms) ? data.started_at_ms : nowMs,
        completedAt: null,
      };
      return withTurns(base, settled.concat([turn]));
    }
    case 'bg_shell_end': {
      const id = data.id || data.bg_id || null;
      if (!id) return state;
      const base = flushPendingSay(state);
      const turns = base.turns.slice();
      const idx = bgShellIndex(turns, id);
      const status = data.cancelled ? 'cancelled' : (data.ok ? 'completed' : 'failed');
      const exitCode = Number.isInteger(data.exit_code) ? data.exit_code : null;
      const summary = typeof data.summary === 'string' ? data.summary : null;
      const completedAt = Number.isFinite(data.completed_at_ms) ? data.completed_at_ms : nowMs;
      if (idx >= 0) {
        turns[idx] = {
          ...turns[idx],
          status,
          ok: Boolean(data.ok && !data.cancelled),
          cancelled: Boolean(data.cancelled),
          exitCode,
          summary,
          completedAt,
        };
      } else {
        turns.push({
          kind: 'bg_shell',
          id,
          command: '',
          workdir: '',
          pid: 0,
          status,
          ok: Boolean(data.ok && !data.cancelled),
          cancelled: Boolean(data.cancelled),
          exitCode,
          summary,
          startedAt: completedAt,
          completedAt,
        });
      }
      return withTurns(base, turns);
    }
    case 'compaction_delta': {
      // Stream the summary into ONE expanded 📝 Compaction block (TUI
      // compaction_block.rs::open_compaction_streaming) so it is visible
      // while the summarizing call runs — never one sys row per chunk; the
      // `compaction` frame replaces the text. The streaming Say lands first
      // so the sealed sub-turn precedes the block.
      const text = typeof data.text === 'string' ? data.text : '';
      if (!text) {
        return state;
      }
      const base = flushPendingSay(state);
      const turns = closeOpenText(flushPendingThink(base.turns)).slice();
      const last = turns[turns.length - 1];
      if (last && last.kind === 'compaction' && last.streaming === true) {
        turns[turns.length - 1] = { ...last, text: (last.text || '') + text };
      } else {
        turns.push({ kind: 'compaction', text, streaming: true });
      }
      return withTurns(base, turns);
    }
    case 'interrupted': {
      // Terminal settle: the streaming Say lands first (flushPendingSay),
      // then the boundary freezes the ladder and retires every running hint.
      const flushed = flushPendingSay(state);
      const turnMs = state.turnStartedAt != null ? Math.max(0, nowMs - state.turnStartedAt) : state.lastTurnMs;
      return withTurns(
        { ...flushed, roundStartedAt: null, frozenRoundMs: null, turnStartedAt: null, lastTurnMs: turnMs },
        settleTerminal(flushed.turns).concat([{ kind: 'sys', text: '⏹ interrupted' }]),
      );
    }
    case 'transcript_reset': {
      // Wire payload is `{}` (runner/event.rs) — the collapsed transcript
      // cannot be rebuilt from the frame. chat.jsx reacts to this event by
      // re-fetching the store snapshot (same path as `done`); here the
      // streaming Say lands (terminal settle = flush) and we close the open
      // text turn so a lost reload still renders sanely.
      // pendingEcho is INTENTIONALLY preserved: the reset fires inside the
      // admitted turn (compound `/act_clear_context <tail>`), and the store
      // snapshot has not recorded the echo yet — the reload re-pushes it
      // (ensurePendingEcho, TUI rebuild_after_reset parity).
      const flushed = flushPendingSay(state);
      return { ...flushed, turns: closeOpenText(settleTerminal(flushed.turns)) };
    }
    case 'done': {
      // A pure-text round (or the turn's final Say round) folds its think
      // turns into a call-less step — no think turn survives above the ladder.
      // The Say lands here too (terminal settle = flush), closed.
      // Turn complete: its echo must never resurface on a later rebuild
      // (TUI parity — a bare /act_clear_context mid-run must not resurrect
      // the previous turn's prompt).
      const flushed = flushPendingSay(state);
      const turnMs = state.turnStartedAt != null ? Math.max(0, nowMs - state.turnStartedAt) : state.lastTurnMs;
      const finalTurns = reconcileOrphanedBgShells(closeOpenText(flushPendingThink(settleTerminal(flushed.turns))), nowMs);
      if (turnMs != null && turnMs > 0 && finalTurns.length > 0) {
        const last = finalTurns[finalTurns.length - 1];
        if (last && last.role === 'assistant' && last.turnDurationMs == null) {
          finalTurns[finalTurns.length - 1] = { ...last, turnDurationMs: turnMs };
        }
      }
      return {
        ...flushed,
        status: 'done',
        pendingEcho: null,
        roundStartedAt: null,
        frozenRoundMs: null,
        turnStartedAt: null,
        lastTurnMs: turnMs,
        turns: finalTurns,
      };
    }
    case 'error': {
      // A lag-marked error (api.rs map_broadcast_result) is a consumer
      // re-sync signal, not a run failure: sse.js restarts from the persisted
      // head while the run keeps producing. Folding it terminal would latch
      // status 'error' mid-run — and, since chat.jsx releases busy on terminal
      // errors, would free the composer for a still-running turn.
      if (data && Number.isFinite(data.lag)) {
        return state;
      }
      // Terminal settle: the streaming Say lands first (flushPendingSay).
      const flushed = flushPendingSay(state);
      const turnMs = state.turnStartedAt != null ? Math.max(0, nowMs - state.turnStartedAt) : state.lastTurnMs;
      return {
        ...flushed,
        status: 'error',
        error: String(data.error || data.message || 'error'),
        pendingEcho: null,
        roundStartedAt: null,
        frozenRoundMs: null,
        turnStartedAt: null,
        lastTurnMs: turnMs,
        turns: reconcileOrphanedBgShells(closeOpenText(flushPendingThink(settleTerminal(flushed.turns))), nowMs),
      };
    }
    default:
      return state;
  }
}

/// The statuses `subagent_end` lands on a block: once one of them is set the
/// child's run is over and no later frame folds into it.
function isTerminalSubagent(status) {
  return status === 'done' || status === 'error' || status === 'cancelled';
}

/// Carry the LIVE 🤖 block internals across a snapshot rebuild (done reload,
/// fleet completion, resync). turnsFromMessages rebuilds a block from its
/// task record with `events: []` / `usage: null` — the store keeps no child
/// frames — so a plain rebuild wiped the child transcript the live fold had
/// accumulated: the expanded body went blank and the drill-in fell back to a
/// replay. For every rebuilt block whose id matches a LIVE block the child
/// fold state travels along (`events`, `usage`, `attemptTurns`, the child's
/// streaming `pendingSay`); status / ok / summary stay the record's (the
/// durable source). A live block still streaming while the record already
/// reads terminal (its `subagent_end` frame sat at/below a replay watermark
/// and is never re-delivered) lands its pending Say first, exactly like
/// `subagent_end` would have. Turns the live list does not know — and every
/// non-subagent turn — pass through untouched; the input array is returned
/// as is when nothing is carried. Pure.
export function carrySubagentLive(rebuilt, live) {
  const next = Array.isArray(rebuilt) ? rebuilt : [];
  const prev = Array.isArray(live) ? live : [];
  if (next.length === 0 || prev.length === 0) {
    return next;
  }
  const liveById = new Map();
  for (const t of prev) {
    if (t && t.kind === 'subagent' && t.id != null) {
      liveById.set(t.id, t); // last match wins, like subagentIndex
    }
  }
  if (liveById.size === 0) {
    return next;
  }
  let out = null;
  for (let i = 0; i < next.length; i += 1) {
    const t = next[i];
    const liveBlock = t && t.kind === 'subagent' && t.id != null ? liveById.get(t.id) : undefined;
    if (!liveBlock) {
      continue;
    }
    const events = Array.isArray(liveBlock.events) ? liveBlock.events : [];
    const pendingSay = liveBlock.pendingSay || '';
    if (events.length === 0 && liveBlock.usage == null && !pendingSay && !liveBlock.attemptTurns) {
      continue; // nothing of the child fold to carry
    }
    const sealed = pendingSay && !isTerminalSubagent(liveBlock.status) && isTerminalSubagent(t.status)
      ? flushPendingSay({ turns: events, pendingSay })
      : null;
    out ||= next.slice();
    out[i] = {
      ...t,
      events: sealed ? sealed.turns : (events.length > 0 ? events : t.events),
      usage: liveBlock.usage != null ? liveBlock.usage : t.usage,
      attemptTurns: liveBlock.attemptTurns || t.attemptTurns,
      pendingSay: sealed ? '' : pendingSay,
    };
  }
  return out || next;
}

// Control command heads (crates/session/src/control_cmd.rs::split_control_prefix).
const CONTROL_HEADS = new Set(['/act', '/plan', '/act_clear_context', '/clear_context']);

/// Mirror of crates/session/src/control_cmd.rs::consumed_echo_text — the one
/// echo contract: a compound control submission echoes only its tail, a bare
/// control command echoes nothing, plain text echoes verbatim.
export function consumedEchoText(prompt) {
  const text = typeof prompt === 'string' ? prompt : '';
  const trimmed = text.trim();
  const head = trimmed.split(/\s+/)[0] || '';
  if (!CONTROL_HEADS.has(head)) {
    return text;
  }
  return trimmed.slice(head.length).trim();
}


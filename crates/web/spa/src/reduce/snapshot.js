// reduce/snapshot.js — the STORE-SNAPSHOT half of the transcript reducers
// (plus the value/state primitives both halves share). Pure: no React, no
// fetch, no DOM; vitest exercises it directly. reduce.js re-exports the
// public API (`turnsFromMessages`, `snapshotTurns`, `usageFromMessages`,
// `ensurePendingEcho`, `resyncState`, `emptyStream`) so callers keep one
// import path; the live SSE fold stays in reduce.js and imports the
// primitives from here (one direction — no cycle).

import {
  appendStepTurn,
  backfillBufferedCall,
  backfillStepsCall,
} from '../steps/reducer.js';
import { imageUrlOf, safeImagesOf } from '../ui/imageSrc.js';
import { lastTurnDurationFromMessages, tokensTotalFromMessages } from '../transcript/tuiMetrics.js';
import { memoizedTurnsFromMessages } from './fastPath.js';

export function emptyStream() {
  // pendingSay: the STREAMING Say buffer while text_delta chunks arrive.
  // It is NOT transcript content yet — chat.jsx renders it as raw
  // `StreamingSay` text in the transcript flow, ABOVE the turn live region
  // (never inside it), and lands in `turns` at the next boundary (round end /
  // next tool or thinking activity / terminal settle / new input) via
  // flushPendingSay. The nested subagent fold carries the same field on the
  // subagent turn so a child's streaming Say survives across frames.
  // pendingEcho: the in-flight turn's user echo (TUI chat_types.rs
  // pending_turn_echo parity) — remembered from submit/steer/queue echo until
  // done/error, kept across transcript_reset so the store-snapshot rebuild
  // can re-push the user boundary (ensurePendingEcho).
  // applySeq: the persisted-seq watermark — the highest event seq whose
  // effects are already folded into `turns` (null = no seq'd frame folded
  // yet). Resync (sse.js onResync → resyncState) sets it from the /seq head
  // so a replay at/below the watermark can never double-fold; live broadcast
  // frames carry no seq and never move it.
  return {
    turns: [],
    usage: null,
    tokensTotal: 0,
    roundStartedAt: null,
    frozenRoundMs: null,
    turnStartedAt: null,
    lastTurnMs: null,
    status: 'idle',
    error: null,
    pendingSay: '',
    pendingEcho: null,
    applySeq: null,
  };
}

/// Mirror of `opencoder_session::compaction::SUMMARY_PREFIX` — the marker a
/// synthetic user message carries when it holds a compaction summary
/// (`compaction_message`: `"{SUMMARY_PREFIX}\n{summary}"`, `synthetic: true`).
export const COMPACTION_SUMMARY_PREFIX = '[Conversation summary so far]';

/// Summary text of a synthetic compaction-summary message, else null. Mirrors
/// the TUI `session_ui/replay.rs::compaction_summary_of`: the text is the
/// Text blocks joined with `\n` (`Message::text()`), and the marker MUST be
/// followed by a newline — anything else is an internal synthetic row.
export function compactionSummaryOf(m) {
  if (!m || m.role !== 'user' || m.synthetic !== true) {
    return null;
  }
  const text = (Array.isArray(m.blocks) ? m.blocks : [])
    .filter((b) => b && typeof b === 'object' && (b.kind || b.type) === 'text')
    .map((b) => (typeof b.text === 'string' ? b.text : ''))
    .join('\n');
  if (!text.startsWith(COMPACTION_SUMMARY_PREFIX + '\n')) {
    return null;
  }
  return text.slice(COMPACTION_SUMMARY_PREFIX.length + 1);
}

/// Store snapshot -> the message list a RESUMED session holds (TUI
/// `resume.rs` + `session_ui/replay.rs` parity). The server keeps a compaction
/// summary on the SESSION ROW: `meta.summary` text plus `meta.summary_seq`,
/// the OFFSET of the summarized head inside `messages` (`load_messages_after`),
/// never as a message row, so a raw snapshot still carries the whole
/// pre-compaction history. A compacted session (summary_seq set, no handoff
/// boundary) resumes as `[summary message, tail]`: rebuild exactly that list
/// so `turnsFromMessages` folds like the TUI's in-memory transcript after
/// `compact`. Without summary text the head still drops (resume loads only the
/// tail); the handoff path (its own boundary message) keeps the raw rows.
/// Pure; the input is never mutated.
export function foldedMessages(messages, meta) {
  const list = Array.isArray(messages) ? messages : [];
  const m = meta && typeof meta === 'object' ? meta : {};
  const skip = num(m.summary_seq);
  if (!(skip > 0) || m.handoff_seq != null) {
    return list;
  }
  const summary = typeof m.summary === 'string' ? m.summary : '';
  const head = summary ? [{
    id: 'compaction-summary',
    role: 'user',
    synthetic: true,
    blocks: [{ kind: 'text', text: COMPACTION_SUMMARY_PREFIX + '\n' + summary }],
    created_at: num(list[0] && list[0].created_at) || 0,
  }] : [];
  return head.concat(list.slice(skip));
}

/// Subagent task record status (store SubagentStatus, snake_case: running /
/// completed / failed / cancelled / unknown) → the status the 🤖 block
/// renders (the values reduce.js `subagent_end` lands). Anything unknown
/// reads as still in flight, never as neutral. `result` (optional) refines
/// one recorded shape: a steer-cancelled task is COMPLETED as failed with
/// the runner's neutral `'cancelled'` text (the live `subagent_end` of the
/// same frame carries `cancelled: true`), so it reads `cancelled` — gray —
/// and not as a red error after a reload.
export function mapSubagentStatus(status, result) {
  if (status === 'completed') {
    return 'done';
  }
  if (status === 'cancelled' || (status === 'failed' && result === 'cancelled')) {
    return 'cancelled';
  }
  if (status === 'failed') {
    return 'error';
  }
  return 'running';
}

/// The session's subagent task records (GET /api/sessions/:id/subagents →
/// `{tasks: [...]}`, api_subagents.rs task_json) keyed by task id. Accepts
/// the raw array or anything else (undefined / a failed fetch) → an empty
/// map, which keeps the legacy flat `task` rows.
function taskRecordsById(subagents) {
  const map = new Map();
  const list = Array.isArray(subagents) ? subagents : [];
  for (const r of list) {
    if (r && typeof r === 'object' && r.id != null && !map.has(r.id)) {
      map.set(r.id, r);
    }
  }
  return map;
}

/// A restored 🤖 block for a `task` tool_use with a matching task record:
/// the reduce.js `subagent_start` + `subagent_end` shape, so the live block
/// and the rebuilt one render (and drill in) identically. `events` start
/// empty — the view replays the child session (subagentView.jsx), and a
/// rebuild that follows a live fold gets the child's events back through
/// reduce.js `carrySubagentLive`. `summary` is the record's full result text
/// (task_result readback); the header clips it (subagentBlock.jsx
/// `summaryTextOf`), the drill-in shows the whole child transcript.
function subagentTurnOf(b, record) {
  const input = b && b.input && typeof b.input === 'object' ? b.input : {};
  return {
    kind: 'subagent',
    id: b.id,
    // Stored alias (v43) wins; kind degrades for pre-alias rows.
    name: record.name || record.kind || 'subagent',
    prompt: typeof input.prompt === 'string' ? input.prompt : '',
    childSessionId: record.child_session_id,
    status: mapSubagentStatus(record.status, record.result),
    ok: record.ok === true && record.status !== 'cancelled',
    summary: typeof record.result === 'string' ? record.result : null,
    events: [],
    usage: null,
    startedAt: num(record.created_at) || null,
  };
}

export function blockToTurns(role, b) {
  if (!b || typeof b !== 'object') {
    return [];
  }
  // Wire blocks are serde-tagged `kind` (core Message ContentBlock); older
  // fixtures used `type`. Accept both — mismatch silently produced EMPTY
  // transcripts from every store snapshot (real-browser acceptance).
  const kind = b.kind || b.type;
  if (kind === 'text') {
    return [{ kind: 'text', role, text: b.text || '' }];
  }
  if (kind === 'reasoning') {
    return [{ kind: 'think', role, text: b.text || '' }];
  }
  if (kind === 'tool_use') {
    return [{ kind: 'tool', role, id: b.id || b.tool_use_id || null, name: b.name || 'tool', input: fmtValue(b.input), output: null, isError: false, durationMs: null }];
  }
  if (kind === 'tool_result') {
    const out = b.output !== undefined && b.output !== null ? b.output : (b.content || []);
    return [{ kind: 'tool', role, id: b.tool_use_id || b.id || null, name: 'result', input: null, output: fmtValue(out), isError: !!b.is_error, durationMs: null }];
  }
  if (kind === 'image' || kind === 'image_url') {
    // Presentation marker, never a Say: `image:true` keeps it from closing
    // the sub-turn (TUI parity: Image blocks never close a turn). `url`
    // carries the safe image source for the renderer (transcript.jsx);
    // an unsafe/missing URL keeps the `[image]` text fallback.
    const url = imageUrlOf(b);
    return [{ kind: 'text', role, text: '[image]', image: true, ...(url ? { url } : {}) }];
  }
  return [];
}

/// Snapshot messages → turns. Message-pair semantics now mirror the TUI
/// replay's BLOCK-ORDER walk (replay.rs): one user input owns one or MORE
/// pairs of (n Steps + Say) - a non-empty assistant Text block is a Say that
/// CLOSES the current sub-turn, so its buffered round (and any dangling
/// reasoning) flushes into the ladder ABOVE the Say, and every tool_use
/// after it opens a NEW ladder BELOW it. Empty assistant text blocks vanish
/// like in the replay; image markers render but never close. Reasoning
/// buffers into a pending-think that the next round's first tool_use
/// consumes (cross-message), else folds as a call-less step at the next
/// Say/boundary/walk end. The user/synthetic/display echo contracts are
/// unchanged. Compaction fold (TUI `load_messages_after(summary_seq)` /
/// `replay_messages` parity): the store keeps the whole history but the
/// console shows the folded transcript `[Compaction, retained tail,
/// continued run]` — a summary message drops every turn accumulated so far
/// (they belong to the summarized head) and renders as ONE `{kind:
/// 'compaction'}` block at its persisted position; several summaries keep
/// only the latest one.
///
/// Subagent restore: `subagents` (OPTIONAL — the session's task records, see
/// taskRecordsById) lets a `task` tool_use whose id has a record come back
/// as the foldable 🤖 block the live stream built (subagent_start /
/// subagent_end), and drops that task's `tool_result` row — its content is
/// the `summary` already carried on the block. Without a matching record
/// (no records fetched, legacy data, a task row not persisted yet) the flat
/// `task` tool turn + its result row stay exactly as before. Pure.
export function turnsFromMessages(messages, subagents, bgShells) {
  const tasks = taskRecordsById(subagents);
  const blocksOf = (m) => (m && m.blocks) || [];
  const hasCompactionInRange = (list, fromIdx) => {
    for (let i = fromIdx; i < list.length; i += 1) {
      if (compactionSummaryOf(list[i]) !== null) return true;
    }
    return false;
  };
  const runRange = (list, startIdx, endIdx, acc) => {
    const { turns, taskResultIds } = acc;
    let { pendingThink, activeTurnStartTs } = acc;
    for (let mi = startIdx; mi < endIdx; mi += 1) {
    const m = list[mi];
    const summary = compactionSummaryOf(m);
    if (summary !== null) {
      turns.length = 0;
      pendingThink = '';
      turns.push({ kind: 'compaction', text: summary, streaming: false });
      continue;
    }
    const role = (m && m.role) || 'assistant';
    const msgTs = num(m && m.created_at);
    if (role === 'user' && !(m && m.synthetic) && msgTs !== null && msgTs > 0) {
      activeTurnStartTs = msgTs;
    }
    // Echo contract (mirrors the TUI replay): synthetic user messages are
    // internal and skipped, UNLESS they carry a verbatim `display` text —
    // skill triggers record the raw `$name` input there. Real user turns
    // prefer `display` over the recorded blocks so the transcript shows the
    // user's input verbatim (`$skill` tokens included), never the resolved
    // clean text the LLM consumes.
    if (role === 'user' && m && m.synthetic && !m.display) {
      continue;
    }
    const displayText = role === 'user' && m && typeof m.display === 'string' && m.display !== ''
      ? m.display
      : null;
    let roundCalls = [];
    let roundThinking = '';
    const blocks = blocksOf(m);
    for (let bi = 0; bi < blocks.length; bi += 1) {
      const b = blocks[bi];
      const bkind = (b && (b.kind || b.type)) || '';
      if (bkind === 'reasoning') {
        pendingThink += (b && b.text) || '';
        continue;
      }
      if (bkind === 'text') {
        const text = typeof (b && b.text) === 'string' ? b.text : '';
        if (role === 'assistant') {
          if (text.trim() === '') {
            // Mirror the TUI replay: empty Say blocks vanish - they neither
            // render nor close the sub-turn.
            continue;
          }
          // A non-empty assistant Text block is a Say: it CLOSES the current
          // sub-turn (TUI replay walks blocks in order - a Text block closes
          // the turn; tool_uses after it belong to the NEXT ladder). Flush
          // the buffered round into the ladder ABOVE the Say first.
          if (roundCalls.length > 0) {
            appendStepTurn(turns, roundThinking || pendingThink, roundCalls);
            roundThinking = '';
            roundCalls = [];
            pendingThink = '';
          } else if (pendingThink) {
            appendStepTurn(turns, pendingThink, []);
            pendingThink = '';
          }
        } else if (pendingThink) {
          // A user text block is a segment boundary: the previous segment's
          // dangling reasoning folds into ITS ladder (floor-aware - below
          // the last Say, above the echo), never into the next segment's
          // round.
          appendStepTurn(turns, pendingThink, []);
          pendingThink = '';
        }
        if (displayText) {
          turns.push({ kind: 'text', role, text: displayText });
          continue;
        }
        const created = blockToTurns(role, b);
        if (role === 'assistant' && activeTurnStartTs !== null && msgTs !== null && msgTs >= activeTurnStartTs) {
          for (const ct of created) {
            if (ct && ct.kind === 'text' && ct.role === 'assistant' && !ct.image) {
              ct.turnDurationMs = msgTs - activeTurnStartTs;
            }
          }
        }
        turns.push(...created);
        continue;
      }
      if (bkind === 'tool_use') {
        const name = (b && b.name) || 'tool';
        if (name === 'task') {
          const record = b && b.id != null ? tasks.get(b.id) : undefined;
          if (record) {
            // Subagent handle with its task record → the foldable 🤖 block.
            // Like the live subagent_start, the block is a boundary: the
            // buffered round and any dangling reasoning land in the ladder
            // ABOVE it (never behind the block). The matching tool_result is
            // remembered so its row is skipped below.
            taskResultIds.add(b.id);
            if (roundCalls.length > 0) {
              appendStepTurn(turns, roundThinking || pendingThink, roundCalls);
              roundThinking = '';
              roundCalls = [];
              pendingThink = '';
            } else if (pendingThink) {
              appendStepTurn(turns, pendingThink, []);
              pendingThink = '';
            }
            turns.push(subagentTurnOf(b, record));
            continue;
          }
          // No record (fetch failed, legacy data): today's flat tool turn.
          turns.push(...blockToTurns(role, b));
          continue;
        }
        // The FIRST tool_use of the message consumes the pending thinking as
        // the step's thinking (coalesce absorbs a trailing thinking run into
        // the next group's first step).
        if (roundCalls.length === 0) {
          roundThinking = pendingThink;
          pendingThink = '';
        }
        roundCalls.push({
          kind: 'tool',
          role,
          id: (b && (b.id || b.tool_use_id)) || null,
          name,
          input: fmtValue(b && b.input),
          output: null,
          isError: false,
          durationMs: null,
          startedAt: msgTs !== null && msgTs > 0 ? msgTs : null,
        });
        continue;
      }
      if (bkind === 'tool_result') {
        const rid = (b && (b.tool_use_id || b.id)) || null;
        // A restored subagent's result rides on its 🤖 block as `summary`;
        // the row would otherwise land as a dangling `result` (the flat
        // task turn it used to patch no longer exists).
        if (rid !== null && taskResultIds.has(rid)) {
          continue;
        }
        const out = fmtValue(b && b.output !== undefined && b.output !== null ? b.output : b.content);
        const images = safeImagesOf(b && b.images);
        const imgField = images.length ? { images } : null;
        const patch = (c) => {
          const inferredDur = c.durationMs == null && c.startedAt != null && msgTs !== null && msgTs >= c.startedAt
            ? msgTs - c.startedAt
            : c.durationMs;
          return { ...c, output: out, isError: !!(b && b.is_error), durationMs: inferredDur, ...(imgField || {}) };
        };
        // Same-message results land in the round buffer before the step is
        // flushed; older groups backfill by id newest-first; task rows keep
        // the legacy flat path.
        const buffered = backfillBufferedCall(roundCalls, rid, patch);
        if (buffered) {
          roundCalls = buffered;
          continue;
        }
        if (backfillStepsCall(turns, rid, patch)) {
          continue;
        }
        const open = findOpenTool(turns, rid);
        if (open >= 0) {
          turns[open] = { ...turns[open], output: out, isError: !!(b && b.is_error), ...(imgField || {}) };
          continue;
        }
      }
      turns.push(...blockToTurns(role, b));
    }
    // End of assistant message: its whole round is ONE step (n calls).
    if (role === 'assistant' && roundCalls.length > 0) {
      appendStepTurn(turns, roundThinking, roundCalls);
    }
    }
    acc.pendingThink = pendingThink;
    acc.activeTurnStartTs = activeTurnStartTs;
  };
  const finalize = (turns, pendingThink, list, bg) => {
    if (pendingThink) {
      appendStepTurn(turns, pendingThink, []);
    }
    return mergeBgShellTurns(turns, list, bg);
  };
  return memoizedTurnsFromMessages(messages, subagents, bgShells, hasCompactionInRange, runRange, finalize);
}

function bgShellTurnFromRecord(rec) {
  const id = rec && (rec.id || rec.bg_id);
  if (!id) return null;
  const rawStatus = String(rec.status || 'running').toLowerCase();
  const status = rawStatus === 'done' ? 'completed' : rawStatus;
  return {
    kind: 'bg_shell',
    id,
    command: typeof rec.command === 'string' ? rec.command : '',
    workdir: typeof rec.workdir === 'string' ? rec.workdir : '',
    pid: Number.isFinite(rec.pid) ? rec.pid : 0,
    status,
    ok: status === 'completed',
    cancelled: status === 'cancelled',
    exitCode: Number.isInteger(rec.exit_code) ? rec.exit_code : null,
    summary: typeof rec.summary === 'string' ? rec.summary : null,
    startedAt: Number.isFinite(rec.started_at) ? rec.started_at : 0,
    completedAt: Number.isFinite(rec.completed_at) ? rec.completed_at : null,
  };
}

function mergeBgShellTurns(turns, messages, bgShells) {
  if (!Array.isArray(bgShells) || bgShells.length === 0) return turns;
  const bgTurns = bgShells
    .map(bgShellTurnFromRecord)
    .filter(Boolean)
    .sort((a, b) => (a.startedAt - b.startedAt) || String(a.id).localeCompare(String(b.id)));
  if (bgTurns.length === 0) return turns;

  let compactionIdx = -1;
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i] && turns[i].kind === 'compaction') {
      compactionIdx = i;
      break;
    }
  }
  if (compactionIdx < 0) {
    return turns.concat(bgTurns);
  }
  let boundaryTs = null;
  const list = Array.isArray(messages) ? messages : [];
  for (let i = list.length - 1; i >= 0; i -= 1) {
    if (compactionSummaryOf(list[i]) !== null) {
      const msgTs = Number.isFinite(list[i].created_at) && list[i].created_at > 0 ? list[i].created_at : null;
      const nextTs = i + 1 < list.length && Number.isFinite(list[i + 1].created_at) && list[i + 1].created_at > 0
        ? list[i + 1].created_at
        : null;
      boundaryTs = nextTs !== null && (msgTs === null || nextTs > msgTs) ? nextTs - 1 : msgTs;
      break;
    }
  }
  const above = [];
  const below = [];
  for (const bg of bgTurns) {
    const isPre = boundaryTs !== null ? bg.startedAt <= boundaryTs : bg.status !== 'running';
    if (isPre) {
      above.push(bg);
    } else {
      below.push(bg);
    }
  }
  const out = turns.slice();
  if (above.length > 0) {
    out.splice(compactionIdx, 0, ...above);
  }
  return below.length > 0 ? out.concat(below) : out;
}

/// Whether `m` renders as a user echo (TUI `replay.rs::user_echo_text`): a
/// real user message, or a synthetic one carrying a verbatim `display`.
function isUserEchoMessage(m) {
  if (!m || m.role !== 'user') {
    return false;
  }
  return !m.synthetic || (typeof m.display === 'string' && m.display !== '');
}

/// Snapshot → `{ turns, compactedPrompt }`. `turns` is turnsFromMessages over
/// `foldedMessages(messages, meta)` (a compacted session folds here) — the
/// OPTIONAL `subagents` records thread through so a rebuilt transcript
/// keeps its 🤖 blocks (see turnsFromMessages);
/// `compactedPrompt` is true when the LAST summary message comes AFTER the
/// last user echo — the in-flight prompt was summarized away, so a rebuild
/// must NOT re-push the remembered echo below the summary (TUI
/// `rebuild_after_reset`: compacting drops `pending_turn_echo`, a
/// clear-context reset keeps it). Pure.
export function snapshotTurns(messages, meta, subagents, bgShells) {
  const list = foldedMessages(messages, meta);
  let summaryIndex = -1;
  let userIndex = -1;
  for (let i = 0; i < list.length; i += 1) {
    if (compactionSummaryOf(list[i]) !== null) {
      summaryIndex = i;
    } else if (isUserEchoMessage(list[i])) {
      userIndex = i;
    }
  }
  return { turns: turnsFromMessages(list, subagents, bgShells), compactedPrompt: summaryIndex > userIndex };
}

export function findOpenTool(turns, id) {
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    const t = turns[i];
    if (t.kind !== 'tool') {
      continue;
    }
    if (t.output === null && (!id || !t.id || t.id === id)) {
      return i;
    }
  }
  return -1;
}

export function fmtValue(v) {
  if (v === undefined || v === null) {
    return '';
  }
  if (typeof v === 'string') {
    return v;
  }
  try {
    return JSON.stringify(v, null, 2);
  } catch {
    return String(v);
  }
}

export function num(v) {
  return typeof v === 'number' && Number.isFinite(v) ? v : null;
}

function activeUsageMessages(messages, meta) {
  const list = Array.isArray(messages) ? messages : [];
  if (!meta || typeof meta !== 'object') {
    return list;
  }
  const handoff = num(meta.handoff_seq);
  if (handoff !== null && (handoff > 0 || meta.handoff_plan != null)) {
    return handoff < list.length ? list.slice(handoff) : [];
  }
  const summarySkip = num(meta.summary_seq);
  if (summarySkip !== null && summarySkip > 0) {
    return summarySkip < list.length ? list.slice(summarySkip) : [];
  }
  return list;
}

/// Snapshot messages → provider-truth context usage of the latest completed
/// round (mirrors TUI `session_ui/replay.rs` `real_context_tokens`).
/// Later non-zero rows overwrite earlier ones instead of summing across rounds;
/// when `meta` carries a handoff or compaction boundary, discarded head rows
/// are excluded first so a fresh clear/compaction renders `—` and `0%`.
export function usageFromMessages(messages, meta = null) {
  const list = activeUsageMessages(messages, meta);
  let latest = null;
  for (const m of list) {
    const u = (m && m.usage) || {};
    const i = num(u.input_tokens) || 0;
    const o = num(u.output_tokens) || 0;
    const rawTotal = num(u.total_tokens);
    const total = rawTotal !== null && rawTotal > 0 ? rawTotal : i + o;
    if (total > 0) {
      const contextWindow = num(u.context_window) || num(u.context_window_tokens) || num(u.max_context_tokens);
      latest = { input: i, output: o, total, contextWindow };
    }
  }
  return latest;
}

/// Mirror of the TUI's rebuild_after_reset echo re-push
/// (session_ui/replay.rs): after a mid-run TranscriptReset the transcript is
/// rebuilt from the store snapshot, but the admitted turn's echo (e.g. the
/// tail of a compound `/act_clear_context <tail>`) is recorded only AFTER the
/// reset fired — the snapshot lacks it, and without re-pushing, the running
/// turn loses its user boundary (its steps merge into the previous turn).
/// If `echo` is non-empty and the LAST user text turn in `turns` does not
/// already carry it, append a user echo turn; otherwise return `turns`
/// unchanged (including an empty echo — nothing to anchor). `dropEcho`
/// (snapshotTurns.compactedPrompt) is the compacting branch: the in-flight
/// prompt was folded INTO the summary, so it must not resurface below it.
export function ensurePendingEcho(turns, echo, options) {
  const text = typeof echo === 'string' ? echo : '';
  if (!text.trim() || !!(options && options.dropEcho)) {
    return turns;
  }
  const list = Array.isArray(turns) ? turns : [];
  for (let i = list.length - 1; i >= 0; i -= 1) {
    if (list[i] && list[i].kind === 'text' && list[i].role === 'user') {
      return list[i].text === text ? list : list.concat([{ kind: 'text', role: 'user', text }]);
    }
  }
  return list.concat([{ kind: 'text', role: 'user', text }]);
}

/// Resync rebuild (round-2 #5): a reconnecting stream must NOT fold its
/// replay tail into the dirty live state — live frames carry no seq, so the
/// client cannot tell which of them the replay re-delivers, and every frame
/// consumed since the last id'd one would double-fold. Instead the fold state
/// is rebuilt from the store snapshot at a watermark: `headSeq` is the /seq
/// head read BEFORE the snapshot fetch, so (i) everything persisted ≤ head
/// has its message effects in the snapshot and is never replayed, (ii) the
/// replay stream opens after=head and only carries the future tail. The
/// snapshot's `draining` flag closes the finished-while-disconnected gap: a
/// run that ended during the outage has its terminal frame at seq ≤ head
/// (never replayed), so a non-draining rebuild lands terminal `done` and
/// releases busy instead of latching 'streaming' forever. The in-flight
/// turn's partial text truncates at the watermark (its message row lands
/// only at turn end) and converges on the done → snapshot reload. The
/// OPTIONAL `subagents` task records restore the 🤖 blocks (snapshotTurns).
/// Pure.
export function resyncState({ messages, meta, draining, headSeq, pendingEcho, subagents, bgShells, preserveTokensTotal = 0 }) {
  const msgs = Array.isArray(messages) ? messages : [];
  const echo = typeof pendingEcho === 'string' ? pendingEcho : null;
  const snapshot = snapshotTurns(msgs, meta, subagents, bgShells);
  const lastTurnMs = lastTurnDurationFromMessages(msgs);
  return {
    ...emptyStream(),
    status: draining ? 'streaming' : 'done',
    // Compacting rebuild: the in-flight prompt sits INSIDE the summary — the
    // echo is neither re-pushed nor remembered (a later reset in the same
    // turn must not resurrect it). Clear-context rebuilds keep both.
    turns: ensurePendingEcho(snapshot.turns, echo, { dropEcho: snapshot.compactedPrompt }),
    usage: usageFromMessages(msgs, meta),
    tokensTotal: tokensTotalFromMessages(msgs, subagents, preserveTokensTotal),
    lastTurnMs: lastTurnMs > 0 ? lastTurnMs : null,
    applySeq: Number.isFinite(headSeq) ? headSeq : null,
    pendingEcho: draining && !snapshot.compactedPrompt ? echo : null,
  };
}

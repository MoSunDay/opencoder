// bubbleItems.js — pure mappers from reduce.js transcript turns to
// @ant-design/x Bubble.List items. Plain JS on purpose (no JSX): the mapping
// rules (stable keys, role naming, usage footer text) are unit-tested in the
// pure-node suite without a DOM.
//
// Turn shapes come from reduce.js: {kind:'text'|'think'|'tool'|'steps'|'sys',
// role:'user'|'assistant', text?, name?, input?, output?, isError?,
// durationMs?, open?, steps?}. X's BubbleContentType accepts AnyObject, so
// items carry the whole turn as `content` and the per-role contentRender in
// transcript.jsx unpacks it.

import { ladderHidden } from './steps/ladder.js';

/// Map a turn to a Bubble.List role key. Text turns split by chat role
/// (user → right-aligned 'user', everything else → 'ai'); think/tool/steps/
/// sys/compaction pass through so each keeps its own borderless content
/// renderer.
export function roleOfTurn(turn) {
  const kind = (turn && turn.kind) || 'text';
  if (kind === 'text') {
    return turn && turn.role === 'user' ? 'user' : 'ai';
  }
  if (kind === 'bg_shell') return 'bgShell';
  if (kind === 'bg_shell_fold') return 'bgShellFold';
  return kind;
}

/// Stable item key: kind + position. Position-based on purpose — the reducer
/// may emit several same-kind turns (e.g. consecutive tool rows), so kind
/// alone would collide, and turn objects have no id in the common path. The
/// same turns array always yields the same key sequence across renders.
/// A 🤖 subagent block is the exception: it keys by its tool-call id
/// (subagentKey) so the block's React identity — and with it the block-local
/// drill-in `viewing` flag — survives the done rebuild, whose snapshot
/// fold can place the block at a different list position than the live
/// stream did.
function turnKey(turn, index) {
  const kind = (turn && turn.kind) || 'text';
  if (kind === 'subagent') return subagentKey(turn, index);
  if (kind === 'bg_shell') {
    const id = turn && turn.id;
    return 'bg_shell:' + (id != null && id !== '' ? id : 'i' + index);
  }
  return kind + ':' + index;
}

/// React key of a subagent block: `'subagent:' + id` (the tool-call id the
/// reducer keys the block by); a block without an id (a malformed
/// subagent_start) falls back to the list position.
export function subagentKey(turn, index) {
  const id = turn && turn.id;
  return 'subagent:' + (id != null && id !== '' ? id : 'i' + index);
}

function isAssistantTurnPart(turn) {
  if (!turn || turn.role !== 'assistant') {
    return false;
  }
  return turn.kind === 'steps' || turn.kind === 'text' || turn.kind === 'think';
}

/// A run part closes the bubble only when it is a Say - non-empty assistant
/// text without the `image` marker (presentation rows never close a Turn).
function isSayPart(part) {
  return !!(part && part.kind === 'text' && part.role === 'assistant'
    && typeof part.text === 'string' && part.text.length > 0 && !part.image);
}

/// Reduced transcript segments → Bubble.List items. A maximal adjacent run of
/// assistant parts containing a steps ladder is one assistant Turn item, and
/// the run ENDS at its Say: the closing speech is the bubble's tail (plus any
/// preceding think/empty parts), so under the pairing contract - one user
/// input alternates [steps, say, steps, say...] - a steps part AFTER a Say
/// starts the NEXT item with its own step count and its own Say. Multiple
/// adjacent step segments before the Say still merge into that single count.
/// Ordinary text-only replies retain the existing ai-item shape. Inside an
/// open run, `sys` rows AND `subagent` blocks are absorbed (they ride in
/// `say`, block order) instead of ending it: a `task` call never enters the
/// ladder, so the subagent block it opens sits between the ladder and the
/// Say that closes it — transparent to the pair, exactly like the TUI
/// (`chat_steps.rs::say_after_group`). A `compaction` block (the 📝
/// summary, reduce.js) is NEVER absorbed: it ends the open run and renders
/// as its own borderless bubble — pre-compaction ladders sit above it,
/// the continued run below it (TUI `[Compaction, tail, continued run]`).
/// Always returns an array and never throws on null/undefined.
function foldBgShellsAboveCompaction(turns) {
  let lastCompaction = -1;
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i] && turns[i].kind === 'compaction') {
      lastCompaction = i;
      break;
    }
  }
  if (lastCompaction <= 0) return turns;
  const hasPreBg = turns.slice(0, lastCompaction).some((t) => t && t.kind === 'bg_shell');
  if (!hasPreBg) return turns;
  const out = [];
  for (let i = 0; i < turns.length;) {
    if (i < lastCompaction && turns[i] && turns[i].kind === 'bg_shell') {
      const shells = [];
      while (i < lastCompaction && turns[i] && turns[i].kind === 'bg_shell') {
        shells.push(turns[i]);
        i += 1;
      }
      out.push({ kind: 'bg_shell_fold', shells });
      continue;
    }
    out.push(turns[i]);
    i += 1;
  }
  return out;
}

export function itemsFromTurns(turns, sayStreaming = false) {
  const rawList = Array.isArray(turns) ? turns : [];
  const list = foldBgShellsAboveCompaction(rawList);
  const items = [];
  // A running ladder that renders zero rows (first in-flight step, or the
  // whole ladder retired while the follower Say streams — steps/ladder.js,
  // TUI chat_steps.rs::settled_steps / chat_flatten.rs) leaves an EMPTY
  // bubble: drop it unless it still carries other parts (a subagent block
  // absorbed before the Say keeps its place, like the TUI's own blocks).
  const hiddenLadder = (turn) => ladderHidden(turn, sayStreaming);
  // Live-only status rows are absent from persisted message snapshots.
  // They must not renumber later ladders and reset the user's disclosure.
  let semanticIndex = 0;
  const positions = list.map((turn, i) => turn?.kind === 'sys' ? `sys-${i}` : semanticIndex++);
  for (let index = 0; index < list.length;) {
    const turn = list[index];
    if (!isAssistantTurnPart(turn)) {
      if (!(turn && turn.kind === 'steps' && hiddenLadder(turn))) {
        items.push({ key: turnKey(turn, positions[index]), role: roleOfTurn(turn), content: turn });
      }
      index += 1;
      continue;
    }
    let end = index;
    let hasSteps = false;
    const parts = [];
    while (end < list.length) {
      const part = list[end];
      if (isAssistantTurnPart(part)) {
        parts.push(part);
        end += 1;
        hasSteps ||= part.kind === 'steps';
        // A Say ends the run INCLUSIVELY - the speech is the Turn's tail,
        // never a middle part (image markers and empty texts do not close).
        if (isSayPart(part)) {
          break;
        }
      } else if (part && part.kind === 'sys' && parts.length > 0) {
        // A sys status row inside an open run is presentation (the retry
        // badge), not a Turn boundary - absorb it so the run's
        // [steps ... say] stays ONE bubble instead of splitting in two.
        parts.push(part);
        end += 1;
      } else if (part && (part.kind === 'subagent' || part.kind === 'bg_shell') && parts.length > 0) {
        // Same for subagent/bg_shell blocks: the Say behind them still closes
        // the ladder above ([steps, subagent/bg_shell, say] is ONE Turn).
        parts.push(part);
        end += 1;
      } else {
        // Anything else (user echo, compaction block, flat tool row) ends
        // the run: the next Say belongs to the ladder below that boundary.
        break;
      }
    }
    if (hasSteps) {
      const stepParts = parts.filter((part) => part.kind === 'steps');
      const steps = stepParts.flatMap((part) => (
        Array.isArray(part.steps) ? part.steps : []
      ));
      const say = parts.filter((part) => part.kind !== 'steps');
      const hasSay = say.some((part) => (
        part.kind === 'text' && !part.image && typeof part.text === 'string' && part.text.trim().length > 0
      ));
      const progressActive = hasSay
        ? false
        : (stepParts.some((part) => part.progressActive === true)
          ? true
          : (stepParts.every((part) => part.progressActive === false) ? false : undefined));
      // Say-row running ownership: a sayStreaming ladder (its Say is
      // streaming) keeps the Turn's "running" hint alive ON THE SAY ROW even
      // though progressActive froze — until fresh ladder activity or a
      // terminal boundary retires the flag. Stays false without any flag
      // (snapshot replay turns never carry one).
      const sayActive = stepParts.some((part) => part.sayStreaming === true);
      const turnDurationMs = say.reduce((acc, p) => (
        p && typeof p.turnDurationMs === 'number' && p.turnDurationMs > 0 ? p.turnDurationMs : acc
      ), null);
      const content = {
        kind: 'assistant_turn',
        role: 'assistant',
        steps,
        say,
        progressActive,
        sayActive,
        ...(turnDurationMs ? { turnDurationMs } : {}),
      };
      if (!(say.length === 0 && hiddenLadder(content))) {
        items.push({ key: 'assistant-turn:' + positions[index], role: 'assistantTurn', content });
      }
    } else {
      parts.forEach((part, offset) => {
        const partIndex = index + offset;
        items.push({ key: turnKey(part, positions[partIndex]), role: roleOfTurn(part), content: part });
      });
    }
    index = end;
  }
  return items;
}

function finiteOr(value, fallback) {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

/// usage → '▲ in X  ▼ out Y  Σ Z' (+ ' · 上下文 N%' only when the stream
/// carried a context-window figure, capped at 999% like the old footer).
/// Missing fields degrade to 0 placeholders so partial llm_usage frames never
/// render "undefined". Same text format as the pre-migration UsageFooter.
export function usageLine(usage) {
  const u = usage || {};
  const input = finiteOr(u.input, 0);
  const output = finiteOr(u.output, 0);
  const total = finiteOr(u.total, 0);
  let pct = '';
  if (finiteOr(u.contextWindow, 0) > 0) {
    pct = ' · 上下文 ' + Math.min(999, Math.round((total / u.contextWindow) * 100)) + '%';
  }
  return '▲ in ' + input + '  ▼ out ' + output + '  Σ ' + total + pct;
}

/// Empty-transcript gate, equivalent to the old TranscriptView logic: the hint
/// shows only when there are no turns AND no usage chip to show.
export function isEmptyTranscript(turns, usage) {
  const noTurns = !Array.isArray(turns) || turns.length === 0;
  return noTurns && !usage;
}

// reduce/compaction.test.js — pure logic (no DOM): the 📝 Compaction fold
// contract, TUI parity (crates/tui/src):
//   (a) live fold (reduce.js): `compaction_delta` streams ONE expanded block
//       (compaction_block.rs::open_compaction_streaming), `compaction`
//       finalizes it in place, dedups a replay twin or appends a collapsed
//       block (finalize_compaction);
//   (b) snapshot fold (reduce/snapshot.js::turnsFromMessages): a summary
//       message drops the summarized head (load_messages_after), several
//       summaries keep the latest, `compactedPrompt` drops the remembered
//       echo (rebuild_after_reset) while a clear-context reset keeps it;
//   (c) `agent_switched` / `model_switched` leave no transcript marker
//       (chat.rs: ModelSwitch/AgentSwitch only finalize the assistant).
import { describe, expect, it } from 'vitest';
import {
  COMPACTION_SUMMARY_PREFIX,
  compactionSummaryOf,
  emptyStream,
  ensurePendingEcho,
  reduceFrame,
  resyncState,
  snapshotTurns,
  turnsFromMessages,
} from '../reduce.js';

const text = (role, t) => ({ role, blocks: [{ kind: 'text', text: t }] });
const summaryMsg = (summary) => ({ role: 'user', synthetic: true, blocks: [{ kind: 'text', text: `${COMPACTION_SUMMARY_PREFIX}\n${summary}` }] });
/// One assistant round: a finished bash call closed by its Say.
const toolRound = (id, say) => ({ role: 'assistant', blocks: [
  { kind: 'tool_use', id, name: 'bash', input: { cmd: 'ls' } },
  { kind: 'tool_result', tool_use_id: id, output: 'ok' },
  { kind: 'text', text: say },
] });

describe('compactionSummaryOf (replay.rs::compaction_summary_of)', () => {
  it('unwraps only a synthetic user message whose text starts with the prefix + newline', () => {
    expect(COMPACTION_SUMMARY_PREFIX).toBe('[Conversation summary so far]');
    expect(compactionSummaryOf(summaryMsg('S1\nS2'))).toBe('S1\nS2');
    // Text blocks join with `\n` (Message::text()).
    const two = { role: 'user', synthetic: true, blocks: [
      { kind: 'text', text: COMPACTION_SUMMARY_PREFIX },
      { kind: 'text', text: 'second block' },
    ] };
    expect(compactionSummaryOf(two)).toBe('second block');
    // Not a summary: real user, non-synthetic, no newline after the marker,
    // other roles, malformed rows.
    expect(compactionSummaryOf({ ...summaryMsg('x'), synthetic: false })).toBeNull();
    expect(compactionSummaryOf({ ...summaryMsg('x'), role: 'assistant' })).toBeNull();
    expect(compactionSummaryOf(text('user', COMPACTION_SUMMARY_PREFIX + ' no newline'))).toBeNull();
    expect(compactionSummaryOf(text('user', 'plain'))).toBeNull();
    expect(compactionSummaryOf(null)).toBeNull();
  });
});

describe('(a) live fold — compaction_delta / compaction frames', () => {
  it('streams every chunk into ONE streaming block, never a sys row per chunk', () => {
    let s = emptyStream();
    s = reduceFrame(s, { event: 'compaction_delta', data: { text: '# Summary\n' } }, 0);
    s = reduceFrame(s, { event: 'compaction_delta', data: { text: '- did A' } }, 1);
    expect(s.turns).toEqual([{ kind: 'compaction', text: '# Summary\n- did A', streaming: true }]);
    // Empty / malformed payloads are ignored (no state change).
    expect(reduceFrame(s, { event: 'compaction_delta', data: {} }, 2)).toBe(s);
    expect(reduceFrame(s, { event: 'compaction_delta', data: { text: '' } }, 2)).toBe(s);
  });

  it('the streaming Say lands first: the sealed sub-turn precedes the block (finalize_assistant)', () => {
    let s = emptyStream();
    s = reduceFrame(s, { event: 'text_delta', data: { text: 'working on it' } }, 0);
    s = reduceFrame(s, { event: 'compaction_delta', data: { text: 'summary so far' } }, 1);
    expect(s.pendingSay).toBe('');
    expect(s.turns.map((t) => t.kind)).toEqual(['text', 'compaction']);
    expect(s.turns[0]).toEqual({ kind: 'text', role: 'assistant', text: 'working on it', open: false });
  });

  it('a finalized block is never appended to: a new delta opens a fresh streaming block', () => {
    let s = emptyStream();
    s = reduceFrame(s, { event: 'compaction', data: { summary: 'first' } }, 0);
    s = reduceFrame(s, { event: 'compaction_delta', data: { text: 'second' } }, 1);
    expect(s.turns).toEqual([
      { kind: 'compaction', text: 'first', streaming: false },
      { kind: 'compaction', text: 'second', streaming: true },
    ]);
  });

  it('`compaction` overwrites the streaming block in place (disclosure stays the user\'s)', () => {
    let s = emptyStream();
    s = reduceFrame(s, { event: 'compaction_delta', data: { text: 'partial' } }, 0);
    const before = s.turns[0];
    s = reduceFrame(s, { event: 'compaction', data: { summary: 'COMPLETE' } }, 1);
    expect(s.turns).toHaveLength(1);
    expect(s.turns[0]).toEqual({ kind: 'compaction', text: 'COMPLETE', streaming: false });
    expect(s.turns[0]).not.toBe(before); // copy-on-write
  });

  it('`compaction` without a streamed block appends a collapsed block (missing summary → "compacted")', () => {
    let s = emptyStream();
    s = reduceFrame(s, { event: 'compaction', data: {} }, 0);
    expect(s.turns).toEqual([{ kind: 'compaction', text: 'compacted', streaming: false }]);
  });

  it('dedups the replay twin wherever it sits — continued output may land after it', () => {
    // transcript_reset → snapshot rebuild rendered the summary head; the
    // run continued below it; the `compaction` frame must not stack a twin.
    let s = emptyStream();
    s = reduceFrame(s, { event: 'compaction', data: { summary: 'TWIN' } }, 0);
    s = reduceFrame(s, { event: 'text_delta', data: { text: 'continued' } }, 1);
    s = reduceFrame(s, { event: 'done', data: {} }, 2);
    expect(s.turns.map((t) => t.kind)).toEqual(['compaction', 'text']);
    expect(reduceFrame(s, { event: 'compaction', data: { summary: 'TWIN' } }, 3)).toBe(s);
    // A DIFFERENT summary is a new block, not a twin.
    s = reduceFrame(s, { event: 'compaction', data: { summary: 'OTHER' } }, 3);
    expect(s.turns.filter((t) => t.kind === 'compaction').map((t) => t.text)).toEqual(['TWIN', 'OTHER']);
  });

  it('`compaction` folds a legacy top-level think run and lands the streaming Say first', () => {
    let s = { ...emptyStream(), turns: [{ kind: 'think', role: 'assistant', text: 'legacy' }] };
    s = reduceFrame(s, { event: 'text_delta', data: { text: 'say' } }, 0);
    s = reduceFrame(s, { event: 'compaction', data: { summary: 'S' } }, 1);
    expect(s.pendingSay).toBe('');
    expect(s.turns.some((t) => t.kind === 'think')).toBe(false);
    expect(s.turns[s.turns.length - 1]).toEqual({ kind: 'compaction', text: 'S', streaming: false });
  });
});

describe('(b) snapshot fold — turnsFromMessages / snapshotTurns', () => {
  const history = () => [
    text('user', 'old prompt 1'),
    toolRound('a1', 'old answer 1'),
    text('user', 'old prompt 2'),
    toolRound('a2', 'old answer 2'),
  ];

  it('renders the summary as ONE compaction block at its persisted position and drops the summarized head', () => {
    const turns = turnsFromMessages([
      ...history(),
      summaryMsg('- old prompt 1 answered\n- old prompt 2 pending'),
      text('assistant', 'continuing the work'),
    ]);
    expect(turns.map((t) => t.kind)).toEqual(['compaction', 'text']);
    expect(turns[0]).toEqual({ kind: 'compaction', text: '- old prompt 1 answered\n- old prompt 2 pending', streaming: false });
    expect(turns[1]).toMatchObject({ kind: 'text', role: 'assistant', text: 'continuing the work' });
  });

  it('keeps the retained tail after the summary: [Compaction, tail, continued run]', () => {
    const turns = turnsFromMessages([
      ...history(),
      summaryMsg('S'),
      text('user', 'tail prompt'),
      toolRound('b1', 'tail answer'),
    ]);
    expect(turns.map((t) => t.kind)).toEqual(['compaction', 'text', 'steps', 'text']);
    expect(turns[1]).toMatchObject({ role: 'user', text: 'tail prompt' });
    expect(turns[3]).toMatchObject({ role: 'assistant', text: 'tail answer' });
  });

  it('several summaries keep only the latest one (everything before it is summarized)', () => {
    const turns = turnsFromMessages([
      summaryMsg('S1'),
      text('user', 'middle'),
      summaryMsg('S2'),
      text('user', 'after'),
    ]);
    expect(turns).toEqual([
      { kind: 'compaction', text: 'S2', streaming: false },
      { kind: 'text', role: 'user', text: 'after' },
    ]);
  });

  it('an empty history / no summary leaves the walk unchanged', () => {
    expect(turnsFromMessages([])).toEqual([]);
    expect(turnsFromMessages(null)).toEqual([]);
    expect(snapshotTurns(undefined)).toEqual({ turns: [], compactedPrompt: false });
    expect(turnsFromMessages(history()).map((t) => t.kind + ':' + t.role)).toEqual([
      'text:user', 'steps:assistant', 'text:assistant', 'text:user', 'steps:assistant', 'text:assistant',
    ]);
  });

  it('compactedPrompt: true when the last summary comes AFTER the last user echo', () => {
    expect(snapshotTurns([...history(), summaryMsg('S')]).compactedPrompt).toBe(true);
    // A user echo after the summary (clear-context style tail) → false.
    expect(snapshotTurns([summaryMsg('S'), text('user', 'again')]).compactedPrompt).toBe(false);
    // Synthetic non-summary rows are not echoes; a display row is.
    expect(snapshotTurns([summaryMsg('S'), { role: 'user', synthetic: true, blocks: [{ kind: 'text', text: 'x' }] }]).compactedPrompt).toBe(true);
    expect(snapshotTurns([summaryMsg('S'), { role: 'user', synthetic: true, display: '$review', blocks: [] }]).compactedPrompt).toBe(false);
    expect(snapshotTurns([]).compactedPrompt).toBe(false);
  });

  it('the compacting rebuild drops the remembered echo; a clear-context reset keeps it', () => {
    const echo = 'the prompt that got summarized';
    // TUI rebuild_after_reset: compacting drops pending_turn_echo.
    const compacted = snapshotTurns([...history(), summaryMsg('S')]);
    const turns = ensurePendingEcho(compacted.turns, echo, { dropEcho: compacted.compactedPrompt });
    expect(turns.some((t) => t.role === 'user')).toBe(false);
    // Clear-context reset (no summary): the echo is re-pushed as the user
    // boundary of the running turn.
    const cleared = snapshotTurns([text('assistant', 'fresh start')]);
    expect(ensurePendingEcho(cleared.turns, echo, { dropEcho: cleared.compactedPrompt }))
      .toEqual([...cleared.turns, { kind: 'text', role: 'user', text: echo }]);
  });

  it('resyncState: the echo is neither re-pushed nor remembered on a compacting rebuild', () => {
    const compacted = resyncState({ messages: [...history(), summaryMsg('S')], draining: true, headSeq: 7, pendingEcho: 'gone' });
    expect(compacted.turns.map((t) => t.kind)).toEqual(['compaction']);
    expect(compacted.pendingEcho).toBeNull();
    expect(compacted.status).toBe('streaming');
    expect(compacted.applySeq).toBe(7);
    const cleared = resyncState({ messages: [text('assistant', 'fresh')], draining: true, headSeq: 7, pendingEcho: 'kept' });
    expect(cleared.turns[cleared.turns.length - 1]).toEqual({ kind: 'text', role: 'user', text: 'kept' });
    expect(cleared.pendingEcho).toBe('kept');
  });
});

describe('(c) agent / model switches', () => {
  it('add no transcript marker and never touch a compaction block', () => {
    let s = emptyStream();
    s = reduceFrame(s, { event: 'compaction', data: { summary: 'S' } }, 0);
    s = reduceFrame(s, { event: 'agent_switched', data: { agent: 'plan' } }, 1);
    s = reduceFrame(s, { event: 'model_switched', data: { model: 'other' } }, 2);
    expect(s.turns).toEqual([{ kind: 'compaction', text: 'S', streaming: false }]);
    expect(s.turns.some((t) => t.kind === 'sys' && /^(agent|model) → /.test(t.text || ''))).toBe(false);
  });
});

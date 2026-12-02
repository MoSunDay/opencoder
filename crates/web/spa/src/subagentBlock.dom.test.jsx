// @vitest-environment jsdom
// SubagentBlock DOM smoke: a done subagent turn renders its fold header
// (🤖 name · status + tag + closed-state summary), expanding reveals the
// folded child events (compact list), and [→ view] opens the child-session
// view (subagentView.jsx) — a full TranscriptView over the child's turns:
//   * a block that already carries reduced `events` (live subagent_child
//     fold) renders them directly, NO stream;
//   * a block without events (restored from a snapshot) replays the child
//     session through openStream (after=0) folded by reduceFrame, a
//     transcript_reset rebuilds from the child store snapshot, and abort()
//     runs when the modal closes.
// ./sse.js is module-mocked (same pattern as sse.test.js); ./api.js is
// mocked because the replay consumes it.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

const { openStreamMock, abortMock } = vi.hoisted(() => ({
  openStreamMock: vi.fn(),
  abortMock: vi.fn(),
}));
vi.mock('./sse.js', () => ({ openStream: openStreamMock }));
vi.mock('./api.js', () => ({
  apiGet: vi.fn().mockResolvedValue({}),
  apiPost: vi.fn().mockResolvedValue({}),
  apiDel: vi.fn().mockResolvedValue({}),
  authFetch: vi.fn(),
}));

import './test/setup-dom.js';
import { apiGet } from './api.js';
import { COMPACTION_SUMMARY_PREFIX } from './reduce.js';
import { TranscriptView } from './transcript.jsx';
import { childLines, statusColorOf, usageTextOf } from './subagentBlock.jsx';
import { SubagentViewModal } from './subagentView.jsx';

const turn = () => ({
  kind: 'subagent',
  id: 'sa1',
  name: 'explore',
  prompt: 'look around',
  childSessionId: 'child-9',
  status: 'done',
  ok: true,
  summary: 'found 3 files',
  events: [
    { kind: 'text', role: 'assistant', text: 'child says hi' },
    { kind: 'think', role: 'assistant', text: 'child thinking' },
    { kind: 'tool', role: 'assistant', name: 'bash', input: 'ls', output: 'a.txt', isError: true, durationMs: 5 },
    { kind: 'sys', text: 'status: running' },
  ],
  usage: { input: 3, output: 4, total: 7, contextWindow: null },
  startedAt: 0,
});

const mount = () => render(
  <TranscriptView turns={[turn()]} usage={null} status="done" error={null} emptyText="无" />,
);

/// A block restored from a store snapshot (reduce/snapshot.js subagent
/// restore): status / summary / child id are known, `events` are not — the
/// view has to replay the child session.
const mountRestored = () => render(
  <TranscriptView turns={[{ ...turn(), events: [] }]} usage={null} status="done" error={null} emptyText="无" />,
);

/// The drill-in modal (antd portals it to body).
const modal = () => document.querySelector('.ant-modal');

beforeEach(() => {
  openStreamMock.mockReset().mockReturnValue({ abort: abortMock });
  abortMock.mockReset();
});

afterEach(() => {
  cleanup();
});

describe('childLines / helpers (pure)', () => {
  it('maps child event kinds and appends the usage line', () => {
    const lines = childLines(turn());
    expect(lines.map((l) => l.kind)).toEqual(['text', 'think', 'tool', 'sys', 'usage']);
    expect(lines[2]).toMatchObject({ kind: 'tool', text: 'bash', isError: true });
    expect(lines[4].text).toBe('Σ 7 tokens');
    expect(childLines(null)).toEqual([]);
    expect(childLines({ events: 'nope' })).toEqual([]);
    expect(childLines({ events: [], usage: null })).toEqual([]);
  });

  it('flattens a steps-shaped child event to one line per call (thinking skipped)', () => {
    const lines = childLines({
      events: [
        {
          kind: 'steps',
          steps: [
            { thinking: 'plan first', calls: [
              { kind: 'tool', name: 'bash', output: null, isError: false },
              { kind: 'tool', name: 'read', output: 'x', isError: true },
            ] },
            { thinking: '', calls: [
              { kind: 'tool', name: 'grep', output: 'y', isError: false },
            ] },
          ],
        },
      ],
      usage: null,
    });
    expect(lines).toEqual([
      { key: 'tool:0:0', kind: 'tool', text: 'bash', isError: false },
      { key: 'tool:0:1', kind: 'tool', text: 'read', isError: true },
      { key: 'tool:0:2', kind: 'tool', text: 'grep', isError: false },
    ]);
    // Degenerate steps events tolerate missing arrays.
    expect(childLines({ events: [{ kind: 'steps' }, { kind: 'steps', steps: null }], usage: null })).toEqual([]);
  });

  it('maps statuses to tag colors and formats usage', () => {
    expect(statusColorOf('running')).toBe('processing');
    expect(statusColorOf('done')).toBe('success');
    expect(statusColorOf('error')).toBe('error');
    expect(statusColorOf('cancelled')).toBe('default');
    expect(usageTextOf(null)).toBeNull();
    expect(usageTextOf({ total: 12 })).toBe('Σ 12 tokens');
  });
});

describe('SubagentContent in the transcript', () => {
  it('renders the fold header with status tag and closed-state summary', () => {
    mount();
    expect(screen.getByText(/🤖 explore · done/)).toBeTruthy();
    expect(screen.getByText('found 3 files')).toBeTruthy(); // summary while closed
    // Collapsed by default — child events stay hidden until expanded.
    expect(screen.queryByText('child says hi')).toBeNull();
  });

  it('expands to reveal the folded child events', async () => {
    const { container } = mount();
    fireEvent.click(container.querySelector('.ant-collapse-header'));
    await waitFor(() => {
      expect(screen.getByText('child says hi')).toBeTruthy();
    });
    expect(screen.getByText('child thinking')).toBeTruthy();
    expect(screen.getByText(/🔧 bash/)).toBeTruthy();
    expect(screen.getByText('status: running')).toBeTruthy();
    expect(screen.getByText('Σ 7 tokens')).toBeTruthy();
  });

  it('a block with live child events drills in WITHOUT a stream and shows the full transcript', async () => {
    mount();
    fireEvent.click(screen.getByText('[→ view]'));
    // The parent stream already folded the child's frames into the block:
    // they render directly — no second /events stream is opened.
    expect(await screen.findByText('← back')).toBeTruthy();
    expect(openStreamMock).not.toHaveBeenCalled();
    expect(modal().style.width).toBe('min(96vw, 1100px)');
    expect(within(modal()).getByText(/· 🤖 explore · done/)).toBeTruthy();
    expect(within(modal()).getByText('← back').closest('a')).toBeTruthy();
    expect(within(modal().querySelector('.ant-modal-title')).getByText('done').closest('.ant-tag-success')).toBeTruthy();
    // The body is the console transcript (Bubble.List), never the compact
    // list: markdown Say, the tool row with its input/output behind the 🔧
    // collapse, and the console usage footer.
    expect(modal().querySelector('.ant-bubble-list')).toBeTruthy();
    expect(within(modal()).getByText('child says hi')).toBeTruthy();
    expect(within(modal()).getByText(/🔧 bash/)).toBeTruthy();
    fireEvent.click(within(modal()).getByText(/🔧 bash/).closest('.ant-collapse-header'));
    expect(within(modal()).getByText('a.txt')).toBeTruthy();
    expect(within(modal()).getByText('input:')).toBeTruthy();
    // The footer chip is the console's usage line (usageLine), not the
    // compact list's 'Σ n tokens'.
    expect(within(modal()).getByText(/▲ in 3\s+▼ out 4\s+Σ 7$/)).toBeTruthy();
    // ← back closes through onClose (see SubagentViewModal below); nothing
    // to abort — no stream was opened.
    fireEvent.click(within(modal()).getByText('← back'));
    expect(abortMock).not.toHaveBeenCalled();
  });

  it('a restored block (no events) replays the child session and aborts on close', async () => {
    mountRestored();
    fireEvent.click(screen.getByText('[→ view]'));
    await waitFor(() => {
      expect(openStreamMock).toHaveBeenCalledTimes(1);
    });
    const cfg = openStreamMock.mock.calls[0][0];
    expect(cfg.path).toBe('/api/sessions/child-9/events');
    expect(cfg.sessionId).toBe('child-9');
    expect(cfg.after).toBe(0);
    expect(await screen.findByText('← back')).toBeTruthy();
    expect(within(modal()).getByText(/· 🤖 explore · done/)).toBeTruthy();
    // Empty replay → the transcript empty state.
    expect(within(modal()).getByText('暂无子会话事件')).toBeTruthy();
    // Folding a live child frame through reduceFrame updates the replay. The
    // streaming Say lives in the turn live region only — a boundary frame
    // (round end) seals it into the transcript first.
    await act(async () => {
      cfg.onFrame({ event: 'text_delta', data: { text: 'replayed line' } });
      cfg.onFrame({ event: 'llm_round_end', data: {} });
    });
    expect(within(modal()).getByText('replayed line')).toBeTruthy();
    // The body is the console transcript (Bubble.List), never a compact list.
    expect(modal().querySelector('.ant-bubble-list')).toBeTruthy();
    expect(within(modal()).getByText('← back').closest('.ant-modal-title')).toBeTruthy();
    // Closing the modal aborts the replay stream.
    fireEvent.click(document.querySelector('.ant-modal-close'));
    await waitFor(() => {
      expect(abortMock).toHaveBeenCalledTimes(1);
    });
  });

  it('a child compaction block is ONE closed header line (TUI subagent compact density)', async () => {
    const lines = childLines({
      events: [
        { kind: 'text', role: 'assistant', text: 'before' },
        { kind: 'compaction', text: '- a\n- b\n', streaming: false },
        { kind: 'compaction', text: 'streaming summary', streaming: true },
      ],
      usage: null,
    });
    expect(lines[1]).toEqual({ key: 'compaction:1', kind: 'compaction', text: '📝 Compaction (2 lines)' });
    expect(lines[2].text).toBe('📝 Compaction (1 lines)');
    // In the fold body: the summary body text never shows, the header does
    // (secondary small text, like sys/usage rows).
    render(
      <TranscriptView
        turns={[{ ...turn(), events: [{ kind: 'text', role: 'assistant', text: 'child says hi' }, { kind: 'compaction', text: '- a\n- b', streaming: false }] }]}
        usage={null}
        status="done"
        error={null}
        emptyText="无"
      />,
    );
    fireEvent.click(screen.getByText(/🤖 explore · done/));
    expect(screen.getByText('📝 Compaction (2 lines)').closest('.ant-typography-secondary')).toBeTruthy();
    expect(screen.queryByText('- a')).toBeNull();
    expect(screen.getByText('child says hi')).toBeTruthy();
  });

  it('a child transcript_reset rebuilds the replay from the child store snapshot (compaction folded)', async () => {
    apiGet.mockResolvedValueOnce({
      messages: [
        { role: 'user', blocks: [{ kind: 'text', text: 'old child prompt' }] },
        { role: 'assistant', blocks: [{ kind: 'text', text: 'old child answer' }] },
        { role: 'user', synthetic: true, blocks: [{ kind: 'text', text: `${COMPACTION_SUMMARY_PREFIX}\n- summarized child work` }] },
        { role: 'assistant', blocks: [{ kind: 'text', text: 'child continued' }] },
      ],
    });
    mountRestored();
    fireEvent.click(screen.getByText('[→ view]'));
    await waitFor(() => {
      expect(openStreamMock).toHaveBeenCalledTimes(1);
    });
    const cfg = openStreamMock.mock.calls[0][0];
    expect(await screen.findByText('← back')).toBeTruthy();
    // Streamed tail BEFORE the reset stays until the snapshot lands.
    await act(async () => {
      cfg.onFrame({ event: 'text_delta', data: { text: 'pre-reset line' } });
      cfg.onFrame({ event: 'llm_round_end', data: {} });
    });
    expect(screen.getByText('pre-reset line')).toBeTruthy();
    await act(async () => {
      cfg.onFrame({ event: 'transcript_reset', data: {} });
    });
    await waitFor(() => {
      expect(apiGet).toHaveBeenCalledWith('/api/sessions/child-9');
    });
    await waitFor(() => {
      expect(screen.getByText('child continued')).toBeTruthy();
    });
    // The streamed tail is replaced by the snapshot rebuild; the summarized
    // head is folded into ONE 📝 header line at the top of the replay.
    expect(screen.queryByText('pre-reset line')).toBeNull();
    expect(screen.queryByText('old child prompt')).toBeNull();
    expect(screen.queryByText('old child answer')).toBeNull();
    expect(screen.queryByText('- summarized child work')).toBeNull();
    expect(screen.getByText('📝 Compaction (1 lines)')).toBeTruthy();
    // Frames after the reset keep folding on top of the rebuilt turns.
    await act(async () => {
      cfg.onFrame({ event: 'text_delta', data: { text: 'post-reset line' } });
      cfg.onFrame({ event: 'llm_round_end', data: {} });
    });
    expect(screen.getByText('post-reset line')).toBeTruthy();
  });

  it('← back and ✕ both close the view through onClose; a missing turn reads as a running subagent', () => {
    const onClose = vi.fn();
    render(<SubagentViewModal turn={{ ...turn(), name: null, status: null }} open onClose={onClose} />);
    expect(within(modal()).getByText(/· 🤖 subagent · running/)).toBeTruthy();
    fireEvent.click(within(modal()).getByText('← back'));
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.click(document.querySelector('.ant-modal-close'));
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it('hides the drill-in link when the child session id is missing', () => {
    render(
      <TranscriptView
        turns={[{ ...turn(), childSessionId: null }]}
        usage={null}
        status="done"
        error={null}
        emptyText="无"
      />,
    );
    expect(screen.getByText(/🤖 explore · done/)).toBeTruthy();
    expect(screen.queryByText('[→ view]')).toBeNull();
  });
});

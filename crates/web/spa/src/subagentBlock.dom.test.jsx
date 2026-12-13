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
// Cancel link (TUI subagent_cancel.rs parity): a RUNNING block inside a
// TranscriptView that owns a session renders `[✕ cancel]` — two clicks inside
// the window POST /subagents/:id/cancel and the link gives way to
// `cancelling…`; without a session no link exists at all.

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
import { apiGet, apiPost } from './api.js';
import { COMPACTION_SUMMARY_PREFIX } from './reduce.js';
import { CANCEL_ARM_MS } from './subagentCancel.js';
import { TranscriptView } from './transcript.jsx';
import { childLines, statusColorOf, summaryTextOf, SUMMARY_MAX, usageTextOf } from './subagentBlock.jsx';
import { turnsFromMessages } from './reduce.js';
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

  it('caps the summary at 120 characters (ellipsis included) on one line', () => {
    expect(SUMMARY_MAX).toBe(120);
    const capped = summaryTextOf('r'.repeat(400));
    expect(capped).toHaveLength(120);
    expect(capped).toBe('r'.repeat(119) + '…');
    // At or below the cap the text is verbatim; whitespace runs collapse.
    expect(summaryTextOf('x'.repeat(120))).toBe('x'.repeat(120));
    expect(summaryTextOf('  found\n  3   files  ')).toBe('found 3 files');
    expect(summaryTextOf('')).toBe('');
    expect(summaryTextOf(null)).toBe('');
    expect(summaryTextOf(42)).toBe('');
    // The cut never ends on a space before the ellipsis.
    expect(summaryTextOf('a'.repeat(118) + ' b' + 'c'.repeat(20))).toBe('a'.repeat(118) + '…');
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

  it('a restored header prints the capped summary, never the whole result text', () => {
    const summary = 'line one\n' + 'detail '.repeat(60) + '\nlast line';
    render(
      <TranscriptView
        turns={[{ ...turn(), events: [], summary }]}
        usage={null}
        status="done"
        error={null}
        emptyText="无"
      />,
    );
    expect(screen.getByText(/🤖 explore · done/)).toBeTruthy();
    const shown = screen.getByText(/line one detail/).textContent;
    expect(shown).toHaveLength(120);
    expect(shown.endsWith('…')).toBe(true);
    expect(screen.queryByText(/last line/)).toBeNull();
    // A full readback of the record (reduce/snapshot.js subagentTurnOf)
    // carries the whole text on the turn; the header is the only thing clipped.
    const [record] = [{ ...turn(), events: [], summary }];
    const block = turnsFromMessages([
      { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'sa1', name: 'task', input: { prompt: 'look around' } }] },
    ], [{ id: 'sa1', kind: 'explore', status: 'completed', child_session_id: 'child-9', result: summary, ok: true, created_at: 0 }])[0];
    expect(block.summary).toBe(summary);
    expect(record.summary).toBe(summary);
  });

  it('an expanded restored block keeps its summary and the drill-in hint instead of an empty pane', async () => {
    const { container } = mountRestored();
    // Closed: the header carries the summary, the body is not rendered.
    expect(screen.getByText('found 3 files')).toBeTruthy();
    expect(screen.getAllByText('[→ view]')).toHaveLength(1);
    fireEvent.click(container.querySelector('.ant-collapse-header'));
    const panel = await waitFor(() => {
      const el = container.querySelector('.ant-collapse-panel');
      expect(el).toBeTruthy();
      return el;
    });
    // Open: the header drops the summary (as for every block) but the
    // event-less body keeps it in view together with the drill-in hint.
    expect(within(panel).getByText('found 3 files')).toBeTruthy();
    expect(screen.getAllByText('[→ view]')).toHaveLength(2);
    const hint = within(panel).getByText('[→ view]');
    // The open header itself no longer repeats the summary.
    expect(within(container.querySelector('.ant-collapse-header')).queryByText('found 3 files')).toBeNull();
    // The body hint drills in exactly like the header link: the child
    // session replay opens; nothing was streamed before the click.
    expect(openStreamMock).not.toHaveBeenCalled();
    fireEvent.click(hint);
    await waitFor(() => {
      expect(openStreamMock).toHaveBeenCalledTimes(1);
    });
    expect(openStreamMock.mock.calls[0][0].path).toBe('/api/sessions/child-9/events');
    expect(await screen.findByText('← back')).toBeTruthy();
    // A block without a child session prints its full summary in the body
    // (nothing else can show it), and no hint.
    cleanup();
    const bare = render(
      <TranscriptView
        turns={[{ ...turn(), events: [], usage: null, childSessionId: null, summary: 's'.repeat(200) }]}
        usage={null}
        status="done"
        error={null}
        emptyText="无"
      />,
    );
    expect(screen.getByText('s'.repeat(119) + '…')).toBeTruthy(); // capped while closed
    fireEvent.click(bare.container.querySelector('.ant-collapse-header'));
    await waitFor(() => {
      expect(screen.getByText('s'.repeat(200))).toBeTruthy();
    });
    expect(screen.queryByText('[→ view]')).toBeNull();
  });

  it('a steer-cancelled task (recorded failed + "cancelled") renders gray cancelled, not a red error', () => {
    // api_subagents.rs task_json of a steer-cancelled task: complete_subagent_task
    // stored status failed with the runner's neutral result text.
    const record = { id: 'sa1', kind: 'explore', status: 'failed', child_session_id: 'child-9', result: 'cancelled', ok: false, created_at: 0 };
    const block = turnsFromMessages([
      { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'sa1', name: 'task', input: { prompt: 'look around' } }] },
    ], [record])[0];
    expect(block).toMatchObject({ kind: 'subagent', status: 'cancelled', ok: false, summary: 'cancelled' });
    const failed = turnsFromMessages([
      { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'sa1', name: 'task', input: { prompt: 'look around' } }] },
    ], [{ ...record, result: 'exit code 1' }])[0];
    expect(failed).toMatchObject({ status: 'error', summary: 'exit code 1' });
    const { container } = render(
      <TranscriptView turns={[block]} usage={null} status="done" error={null} emptyText="无" />,
    );
    const header = container.querySelector('.ant-collapse-header');
    expect(within(header).getByText(/🤖 explore · cancelled/)).toBeTruthy();
    const tag = header.querySelector('.ant-tag');
    expect(tag.textContent).toBe('cancelled');
    expect(tag.classList.contains('ant-tag-default')).toBe(true);
    expect(tag.classList.contains('ant-tag-error')).toBe(false);
    expect(header.querySelector('.ant-tag-error')).toBeNull();
    // A genuinely failed record still reads as the red error tag.
    cleanup();
    const other = render(
      <TranscriptView turns={[failed]} usage={null} status="done" error={null} emptyText="无" />,
    );
    const failedTag = other.container.querySelector('.ant-collapse-header .ant-tag');
    expect(failedTag.textContent).toBe('error');
    expect(failedTag.classList.contains('ant-tag-error')).toBe(true);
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
    expect(within(modal()).getByText('bash')).toBeTruthy();
    expect(within(modal()).getByText('ls')).toBeTruthy();
    fireEvent.click(within(modal()).getByText('bash').closest('.ant-collapse-header'));
    expect(within(modal()).getByText('a.txt')).toBeTruthy();
    expect(within(modal()).queryByText('input:')).toBeNull();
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

describe('cancel link on a running block (SubagentCancelContext)', () => {
  // Only Date is faked: the arm window is measured on Date.now(), while
  // waitFor / antd keep their real timers.
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'], now: 10_000 });
    apiPost.mockReset().mockResolvedValue({ ok: true, fired: true });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  const runningTurn = () => ({ ...turn(), status: 'running' });
  const mountRunning = (props) => render(
    <TranscriptView turns={[runningTurn()]} usage={null} status="streaming" error={null} emptyText="无" {...props} />,
  );
  const cancelLink = () => screen.queryByText('[✕ cancel]');
  const armedLink = () => screen.queryByText('[✕ again?]');

  it('renders [✕ cancel] for a running subagent with a session, and none without one', () => {
    mountRunning({ sessionId: 'sess-1', onNotice: vi.fn() });
    expect(screen.getByText(/🤖 explore · running/)).toBeTruthy();
    expect(cancelLink()).toBeTruthy();
    expect(cancelLink().closest('a')).toBeTruthy();
    cleanup();
    // No session → the provider carries null: no link anywhere in the tree.
    const { container } = mountRunning();
    expect(screen.getByText(/🤖 explore · running/)).toBeTruthy();
    expect(cancelLink()).toBeNull();
    expect(container.textContent).not.toContain('✕');
    cleanup();
    // A finished block never offers the link even with a session.
    render(<TranscriptView turns={[turn()]} usage={null} status="done" error={null} emptyText="无" sessionId="sess-1" />);
    expect(screen.getByText(/🤖 explore · done/)).toBeTruthy();
    expect(cancelLink()).toBeNull();
  });

  it('the first click arms ([✕ again?], no POST); the second inside the window fires and shows cancelling…', async () => {
    let resolveCancel;
    apiPost.mockImplementation(() => new Promise((resolve) => { resolveCancel = resolve; }));
    const onNotice = vi.fn();
    mountRunning({ sessionId: 'sess-1', onNotice });
    fireEvent.click(cancelLink());
    expect(armedLink()).toBeTruthy();
    expect(cancelLink()).toBeNull();
    expect(apiPost).not.toHaveBeenCalled();
    // Second click exactly at the window edge (CANCEL_ARM_MS) still fires.
    vi.setSystemTime(10_000 + CANCEL_ARM_MS);
    fireEvent.click(armedLink());
    await waitFor(() => {
      expect(apiPost).toHaveBeenCalledWith('/api/sessions/sess-1/subagents/sa1/cancel');
    });
    expect(onNotice).not.toHaveBeenCalled();
    // While the request flies the link is gone, replaced by the pending text.
    expect(screen.getByText('cancelling…')).toBeTruthy();
    expect(cancelLink()).toBeNull();
    expect(armedLink()).toBeNull();
    // The status tag stays as it was.
    expect(screen.getByText(/🤖 explore · running/)).toBeTruthy();
    await act(async () => {
      resolveCancel({ ok: true, fired: true });
    });
    // Fired → the link stays hidden until the live frame flips the status.
    expect(screen.getByText('cancelling…')).toBeTruthy();
    expect(cancelLink()).toBeNull();
  });

  it('a refused cancel (404/409) restores the link and raises an error notice', async () => {
    apiPost.mockRejectedValue(new Error('HTTP 409'));
    const onNotice = vi.fn();
    mountRunning({ sessionId: 'sess-1', onNotice });
    fireEvent.click(cancelLink());
    vi.setSystemTime(10_000 + 500);
    fireEvent.click(armedLink());
    await waitFor(() => {
      expect(onNotice).toHaveBeenCalledTimes(1);
    });
    const notice = onNotice.mock.calls[0][0];
    expect(notice.type).toBe('error');
    expect(notice.text).toContain('subagent 已结束');
    await waitFor(() => {
      expect(cancelLink()).toBeTruthy();
    });
    expect(screen.queryByText('cancelling…')).toBeNull();
  });

  it('a lapsed arm re-arms instead of firing, and the status flip retires the link', async () => {
    apiPost.mockResolvedValue({ ok: true, fired: true });
    const { rerender } = mountRunning({ sessionId: 'sess-1', onNotice: vi.fn() });
    fireEvent.click(cancelLink());
    vi.setSystemTime(10_000 + CANCEL_ARM_MS + 1);
    fireEvent.click(armedLink());
    expect(apiPost).not.toHaveBeenCalled(); // re-armed, nothing fired
    expect(armedLink()).toBeTruthy();
    vi.setSystemTime(10_000 + CANCEL_ARM_MS + 2);
    fireEvent.click(armedLink());
    await waitFor(() => {
      expect(apiPost).toHaveBeenCalledTimes(1);
    });
    expect(screen.getByText('cancelling…')).toBeTruthy();
    // The live subagent_end{cancelled} frame flips the turn status: neither
    // the link nor the pending text survives it.
    rerender(
      <TranscriptView
        turns={[{ ...runningTurn(), status: 'cancelled' }]}
        usage={null}
        status="streaming"
        error={null}
        emptyText="无"
        sessionId="sess-1"
      />,
    );
    expect(screen.getByText(/🤖 explore · cancelled/)).toBeTruthy();
    expect(cancelLink()).toBeNull();
    expect(screen.queryByText('cancelling…')).toBeNull();
  });
});

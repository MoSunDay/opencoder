// @vitest-environment jsdom — LADDER RETIRE (TUI chat_flatten.rs /
// chat_steps.rs::settled_steps / chat_live_turn.rs parity), driven through
// the REAL reducer and mounted EXACTLY as chat.jsx orders the transcript
// scroll flow: TranscriptView → StreamingSay → TurnLiveRegion, with
// `sayStreaming` computed from pendingSay like chat.jsx does.
//   * while a sub-turn runs, its in-flight LAST step lives ONLY in the live
//     region (the folded `N Steps` row counts the settled steps; the first
//     in-flight step renders ZERO rows and its empty bubble drops);
//   * the moment a Say streams, ladder + region retire together (only the
//     raw Say block stays) and return on seal as `N Steps: preview`.
// ./sse.js is module-mocked (transitively imported via subagentBlock.jsx).
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';

vi.mock('./sse.js', () => ({ openStream: vi.fn() }));
vi.mock('./api.js', () => ({
  apiGet: vi.fn().mockResolvedValue({}),
  apiPost: vi.fn().mockResolvedValue({}),
  apiDel: vi.fn().mockResolvedValue({}),
  authFetch: vi.fn(),
}));

import './test/setup-dom.js';
import { emptyStream, reduceFrame } from './reduce.js';
import { StreamingSay, TurnLiveRegion } from './stepsBlock.jsx';
import { TranscriptView } from './transcript.jsx';

const frame = (event, data) => ({ event, data });
const toolStart = (id, name, input) => frame('tool_start', { id, name, input });
const toolEnd = (id, output) => frame('tool_end', { id, output });

/// chat.jsx's exact flow + sayStreaming derivation.
const mountFlow = (stream) => {
  const view = (s) => {
    const sayStreaming = (s.pendingSay || '').trim().length > 0;
    return (
      <>
        <TranscriptView turns={s.turns} usage={null} status="streaming" error={null} emptyText="无" sayStreaming={sayStreaming} />
        <StreamingSay text={s.pendingSay} />
        <TurnLiveRegion turns={s.turns} sayStreaming={sayStreaming} />
      </>
    );
  };
  const mounted = render(view(stream));
  return { ...mounted, rerenderFlow: (s) => mounted.rerender(view(s)) };
};

afterEach(() => {
  cleanup();
});

describe('in-flight step (settled_steps)', () => {
  it('the first running step renders NO ladder row — the live region is the turn\'s only surface', () => {
    let s = reduceFrame(emptyStream(), toolStart('t1', 'bash', 'ls -la'), 0);
    const { container } = mountFlow(s);
    expect(s.turns).toHaveLength(1);
    expect(container.querySelectorAll('.ant-bubble')).toHaveLength(0);
    expect(screen.queryByText(/Steps?$/)).toBeNull();
    const region = container.querySelector('[data-turn-live-region]');
    expect(region).toBeTruthy();
    expect(within(region).getByText(/🔧 bash/)).toBeTruthy();
    // Exactly ONE running hint: the live call row's (no L0 tag exists).
    expect(screen.getAllByText('running')).toHaveLength(1);
  });

  it('a settled step plus an in-flight one: the folded row counts N-1 and excludes the in-flight step', () => {
    let s = reduceFrame(emptyStream(), toolStart('t1', 'bash', 'ls -la'), 0);
    s = reduceFrame(s, toolEnd('t1', 'total 8'), 1);
    s = reduceFrame(s, frame('reasoning_delta', { text: 'now read the entrypoint' }), 2);
    s = reduceFrame(s, toolStart('t2', 'read', 'src/main.rs'), 3);
    const mounted = mountFlow(s);
    expect(screen.getByText('1 Step')).toBeTruthy();
    // Open the ladder (then its one step row): only the SETTLED step has
    // a row — the in-flight one is nowhere in the bubble.
    fireEvent.click(screen.getByText('1 Step'));
    expect(screen.getAllByText(/Step\(1\)/)).toHaveLength(1);
    expect(screen.queryByText(/Step\(2\)/)).toBeNull();
    fireEvent.click(screen.getByText(/Step\(1\)/));
    expect(screen.getByText('1 Function call')).toBeTruthy();
    fireEvent.click(screen.getByText('1 Function call'));
    expect(screen.getByText(/🔧 bash/)).toBeTruthy();
    // The in-flight step streams in the region instead — never in the bubble.
    const region = mounted.container.querySelector('[data-turn-live-region]');
    expect(within(region).getByText(/🔧 read/)).toBeTruthy();
    expect(within(region).getByText('now read the entrypoint')).toBeTruthy();
    const bubble = mounted.container.querySelector('.ant-bubble');
    expect(within(bubble).queryByText(/🔧 read/)).toBeNull();
    expect(within(bubble).queryByText('now read the entrypoint')).toBeNull();
    // L0 tag + the open call row's tag.
    expect(screen.getAllByText('running')).toHaveLength(2);
  });
});

describe('Say streaming retires the ladder and the region (chat_flatten.rs)', () => {
  /// One settled step (bash) + a second step opened by a reasoning run whose
  /// `read` call is still in flight.
  const running = () => {
    let s = reduceFrame(emptyStream(), toolStart('t1', 'bash', 'ls -la'), 0);
    s = reduceFrame(s, toolEnd('t1', 'total 8'), 1);
    s = reduceFrame(s, frame('reasoning_delta', { text: 'now read the entrypoint' }), 2);
    s = reduceFrame(s, toolStart('t2', 'read', 'src/main.rs'), 3);
    return s;
  };

  it('the Say\'s first chunk clears the `N Steps` row, the live region and the bubble — only the raw Say stays', () => {
    const s0 = running();
    const mounted = mountFlow(s0);
    expect(screen.getByText('1 Step')).toBeTruthy();
    expect(mounted.container.querySelector('[data-turn-live-region]')).toBeTruthy();
    const s = reduceFrame(s0, frame('text_delta', { text: 'Here is the plan' }), 4);
    expect(s.turns).toBe(s0.turns); // chunks never touch the turn array
    mounted.rerenderFlow(s);
    expect(screen.getByText('Here is the plan').closest('[data-turn-streaming-say]')).toBeTruthy();
    expect(mounted.container.querySelectorAll('.ant-bubble')).toHaveLength(0);
    expect(mounted.container.querySelector('[data-turn-live-region]')).toBeNull();
    expect(screen.queryByText('1 Step')).toBeNull();
    expect(screen.queryByText(/🔧 read/)).toBeNull();
    expect(screen.queryByText('running')).toBeNull();
    // No 💬 Say marker on any live surface.
    expect(screen.queryByText(/💬 Say/)).toBeNull();
  });

  it('the Say lands at the next tool call: the sealed sub-turn returns as ONE folded row + its Say; the fresh ladder\'s in-flight step takes the region', () => {
    const mounted = mountFlow(running());
    let s = reduceFrame(running(), frame('text_delta', { text: 'Here is the plan' }), 4);
    mounted.rerenderFlow(s);
    s = reduceFrame(s, toolStart('t3', 'grep', 'TODO'), 5);
    mounted.rerenderFlow(s);
    expect(s.pendingSay).toBe('');
    // First sub-turn: 2 steps + its Say, sealed → ONE bubble: the folded
    // `2 Steps` row with the Say body under it (the Say left the flow).
    expect(screen.getByText('Say(2 steps):')).toBeTruthy();
    expect(screen.getByText('Here is the plan').closest('[data-turn-streaming-say]')).toBeNull();
    expect(screen.queryByText(/💬 Say/)).toBeNull();
    // Second sub-turn: first in-flight step → no row of its own, the live
    // region alone (ONE `Say(n steps):` row in the whole transcript; the only
    // running hint is the open call row's).
    const region = mounted.container.querySelector('[data-turn-live-region]');
    expect(within(region).getByText(/🔧 grep/)).toBeTruthy();
    expect(screen.getAllByText('running')).toHaveLength(1);
    expect(screen.queryByText('1 Step')).toBeNull();
    expect(screen.getAllByText(/^Say\(\d+ steps?\):$/)).toHaveLength(1);
  });

  it('terminal done seals the sub-turn: the full `N Steps` row returns with its Say, no region, no streaming block', () => {
    let s = reduceFrame(running(), frame('text_delta', { text: 'Final answer' }), 4);
    s = reduceFrame(s, frame('done', {}), 5);
    const mounted = mountFlow(s);
    expect(s.pendingSay).toBe('');
    expect(screen.getByText('Say(2 steps):')).toBeTruthy();
    expect(screen.getByText('Final answer').closest('[data-turn-streaming-say]')).toBeNull();
    expect(mounted.container.querySelectorAll('.ant-bubble')).toHaveLength(1);
    expect(mounted.container.querySelector('[data-turn-live-region]')).toBeNull();
    expect(mounted.container.querySelector('[data-turn-streaming-say]')).toBeNull();
    expect(screen.queryByText('running')).toBeNull();
  });

  it('a whitespace-only first chunk does not retire anything (sayStreaming needs non-blank text)', () => {
    const mounted = mountFlow(running());
    mounted.rerenderFlow(reduceFrame(running(), frame('text_delta', { text: '\n' }), 4));
    expect(screen.getByText('1 Step')).toBeTruthy();
    expect(mounted.container.querySelector('[data-turn-live-region]')).toBeTruthy();
  });

  it('an absorbed subagent block keeps its bubble while the ladder retires', () => {
    const subagent = { kind: 'subagent', id: 'sa1', name: 'explore', prompt: 'look', status: 'done', ok: true, summary: 'found', events: [], childSessionId: null };
    let s = running();
    s = { ...s, turns: [...s.turns, subagent], pendingSay: 'streaming now' };
    const mounted = mountFlow(s);
    expect(mounted.container.querySelectorAll('.ant-bubble')).toHaveLength(1);
    expect(screen.getByText(/🤖 explore/)).toBeTruthy();
    expect(screen.queryByText('1 Step')).toBeNull();
  });
});

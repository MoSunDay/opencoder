// @vitest-environment jsdom
// StepsBlock DOM drill-down: Turn → Step → Function call. Zero clicks render
// the collapsed `2 Steps` (or, once the turn has its own Say, the
// `2 Steps: {preview}` header) summary plus Say in ONE assistant
// bubble. Opening
// the Turn reveals Steps; opening a Step reveals Thinking + N Function calls;
// opening that aggregate reveals call rows, and a call reveals its result.
// Collapse-all works both ways: Ctrl+L on window and the `⤒ 收起`
// link bump the epoch key on Bubble.List, remounting every bubble so all
// (uncontrolled) Collapses reset closed.
// ./sse.js is module-mocked like subagentBlock.dom.test.jsx (transitively
// imported via subagentBlock.jsx; no drill-in is opened here).

import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';

const { openStreamMock } = vi.hoisted(() => ({ openStreamMock: vi.fn() }));
vi.mock('./sse.js', () => ({ openStream: openStreamMock }));
vi.mock('./api.js', () => ({
  apiGet: vi.fn().mockResolvedValue({}),
  apiPost: vi.fn().mockResolvedValue({}),
  apiDel: vi.fn().mockResolvedValue({}),
  authFetch: vi.fn(),
}));

import './test/setup-dom.js';
import { TranscriptView } from './transcript.jsx';
import { TurnLiveRegion } from './stepsBlock.jsx';
import { MONO_VAR } from './ui/mono.js';

const stepsTurn = () => ({
  kind: 'steps',
  role: 'assistant',
  steps: [
    {
      thinking: 'look at the repo first',
      calls: [
        { kind: 'tool', role: 'assistant', id: 'a1', name: 'bash', input: 'ls -la', output: 'total 8', isError: false, durationMs: 1200, startedAt: 0 },
      ],
    },
    {
      thinking: '',
      calls: [
        { kind: 'tool', role: 'assistant', id: 'b1', name: 'read', input: 'src/main.rs', output: 'fn main() {}', isError: false, durationMs: 300, startedAt: 0 },
      ],
    },
  ],
});

const mount = (turns) => render(
  <TranscriptView turns={turns || [stepsTurn()]} usage={null} status="streaming" error={null} emptyText="无" />,
);

/// Live tests mount the transcript scroll flow EXACTLY as chat.jsx orders
/// it inside the scroll container: the message list (TranscriptView), then
/// the STREAMING Say (the reducer's pendingSay — RAW text in the flow, no
/// 💬 Say marker; it lands as a message at flush), then the TURN LIVE
/// REGION (steps ONLY; it clears on settle). The Say block mirrors
/// chat.jsx's `data-turn-streaming-say` div — it NEVER enters the region.
/// `sayStreaming` is threaded to BOTH surfaces like chat.jsx does (a Say
/// streaming below the list retires every running ladder + the region).
const sayStreamingOf = (say) => !!say && say.trim().length > 0;
const mountWithLiveRegion = (turns, say) => render(
  <>
    <TranscriptView turns={turns || [stepsTurn()]} usage={null} status="streaming" error={null} emptyText="无" sayStreaming={sayStreamingOf(say)} />
    {say ? (
      <div
        data-turn-streaming-say
        style={{ marginTop: 8, fontFamily: MONO_VAR, fontSize: 12, whiteSpace: 'pre-wrap', color: 'var(--oc-text-tertiary)', marginBottom: 0 }}
      >
        {say}
      </div>
    ) : null}
    <TurnLiveRegion turns={turns || [stepsTurn()]} sayStreaming={sayStreamingOf(say)} />
  </>,
);

/// Rerender BOTH surfaces together (same shape as mountWithLiveRegion).
const rerenderWithLiveRegion = (mounted, turns, say) => mounted.rerender(
  <>
    <TranscriptView turns={turns} usage={null} status="streaming" error={null} emptyText="无" sayStreaming={sayStreamingOf(say)} />
    {say ? (
      <div
        data-turn-streaming-say
        style={{ marginTop: 8, fontFamily: MONO_VAR, fontSize: 12, whiteSpace: 'pre-wrap', color: 'var(--oc-text-tertiary)', marginBottom: 0 }}
      >
        {say}
      </div>
    ) : null}
    <TurnLiveRegion turns={turns} sayStreaming={sayStreamingOf(say)} />
  </>,
);

afterEach(() => {
  cleanup();
});

describe('StepsContent three-level drill-down', () => {
  it('renders ONLY the group row at zero clicks — the whole ladder stays out of the DOM', () => {
    mount();
    expect(screen.getByText('2 Steps')).toBeTruthy();
    // Step, Thinking, function-call rows and results are all hidden.
    expect(screen.queryByText(/Step\(1\)/)).toBeNull();
    expect(screen.queryByText(/Step\(2\)/)).toBeNull();
    expect(screen.queryByText('💭 Thinking')).toBeNull();
    expect(screen.queryByText(/Function call/)).toBeNull();
    expect(screen.queryByText('bash')).toBeNull();
    expect(screen.queryByText('ls -la')).toBeNull();
    expect(screen.queryByText('total 8')).toBeNull();
  });

  it('clicking the group row reveals the step rows; thinking stays hidden (L0 → L1)', () => {
    mount();
    fireEvent.click(screen.getByText('2 Steps'));
    expect(screen.getByText(/Step\(1\)/)).toBeTruthy();
    expect(screen.getByText(/Step\(2\)/)).toBeTruthy();
    // Not drilled into Step(1) yet: no thinking, no aggregate row, no calls.
    expect(screen.queryByText('💭 Thinking')).toBeNull();
    expect(screen.queryByText('look at the repo first')).toBeNull();
    expect(screen.queryByText(/Function call/)).toBeNull();
    expect(screen.queryByText('bash')).toBeNull();
  });

  it('clicking a step row shows thinking + calls aggregate, not call rows', () => {
    mount();
    fireEvent.click(screen.getByText('2 Steps'));
    fireEvent.click(screen.getByText(/Step\(1\)/));
    expect(screen.getByText('💭 Thinking')).toBeTruthy();
    expect(screen.getByText('look at the repo first')).toBeTruthy();
    expect(screen.getByText('1 Function call')).toBeTruthy();
    expect(screen.queryByText('bash')).toBeNull();
    expect(screen.queryByText('ls -la')).toBeNull();
    expect(screen.queryByText('total 8')).toBeNull();
  });

  it('shows executed command inline in collapsed call row and expands only result on click (TUI parity)', () => {
    mount();
    fireEvent.click(screen.getByText('2 Steps'));
    fireEvent.click(screen.getByText(/Step\(1\)/));
    fireEvent.click(screen.getByText('1 Function call'));
    // Collapsed header already reveals WHAT ran; output stays hidden until clicked.
    expect(screen.getByText('bash')).toBeTruthy();
    expect(screen.getByText('ls -la')).toBeTruthy();
    expect(screen.queryByText('total 8')).toBeNull();
    fireEvent.click(screen.getByText('bash'));
    expect(screen.getByText('total 8')).toBeTruthy();
    expect(screen.queryByText('input:')).toBeNull();
  });

  it('keeps user disclosure state when new output rerenders the turn', () => {
    const initial = stepsTurn();
    // Settled turn: without `progressActive: false` the null-output
    // fallback marks the turn running and the live area would stream below
    // the ladder (it never opens anything, but keep the fixture settled).
    initial.progressActive = false;
    initial.steps[0].calls[0].output = null;
    const mounted = mount([initial]);
    fireEvent.click(screen.getByText('2 Steps'));
    fireEvent.click(screen.getByText(/Step\(1\)/));
    fireEvent.click(screen.getByText('1 Function call'));
    fireEvent.click(screen.getByText('bash'));

    const updated = stepsTurn();
    updated.progressActive = false;
    updated.steps[0].calls[0].output = 'new streamed output';
    mounted.rerender(
      <TranscriptView turns={[updated]} usage={null} status="streaming" error={null} emptyText="无" />,
    );

    expect(screen.getByText(/Step\(1\)/)).toBeTruthy();
    expect(screen.getByText('1 Function call')).toBeTruthy();
    expect(screen.getByText('bash')).toBeTruthy();
    expect(screen.getByText('new streamed output')).toBeTruthy();

    fireEvent.click(screen.getByText('2 Steps'));
    expect(
      screen.getByText('2 Steps').closest('.ant-collapse-item').classList.contains('ant-collapse-item-active'),
    ).toBe(false);
    updated.steps[0].calls[0].output = 'later output';
    mounted.rerender(
      <TranscriptView turns={[updated]} usage={null} status="streaming" error={null} emptyText="无" />,
    );
    expect(
      screen.getByText('2 Steps').closest('.ant-collapse-item').classList.contains('ant-collapse-item-active'),
    ).toBe(false);
  });

  it('Ctrl+L collapses the fully-drilled ladder back to the lone group row', () => {
    mount();
    fireEvent.click(screen.getByText('2 Steps'));
    fireEvent.click(screen.getByText(/Step\(1\)/));
    fireEvent.click(screen.getByText('1 Function call'));
    fireEvent.click(screen.getByText('bash'));
    expect(screen.getByText('total 8')).toBeTruthy();
    fireEvent.keyDown(window, { key: 'l', ctrlKey: true });
    expect(screen.getByText('2 Steps')).toBeTruthy();
    expect(screen.queryByText(/Step\(1\)/)).toBeNull();
    expect(screen.queryByText('look at the repo first')).toBeNull();
    expect(screen.queryByText('bash')).toBeNull();
    expect(screen.queryByText('total 8')).toBeNull();
  });

  it('the ⤒ 收起 link resets the ladder the same way', () => {
    mount();
    fireEvent.click(screen.getByText('2 Steps'));
    fireEvent.click(screen.getByText(/Step\(2\)/));
    fireEvent.click(screen.getByText('1 Function call'));
    expect(screen.getByText('read')).toBeTruthy();
    fireEvent.click(screen.getByText('⤒ 收起'));
    expect(screen.getByText('2 Steps')).toBeTruthy();
    expect(screen.queryByText(/Step\(2\)/)).toBeNull();
    expect(screen.queryByText('read')).toBeNull();
  });

  it('shows progress with a 12px gap even after calls finish, until Say starts', () => {
    const running = stepsTurn();
    running.progressActive = true;
    mount([running]);
    const tag = screen.getByText('running').closest('.oc-tui-running');
    expect(tag).toBeTruthy();
    expect(tag.style.marginLeft).toBe('12px');
    expect(screen.queryByText('error')).toBeNull();
  });

  it('a Say without sayActive retires the running tag and the header becomes the Say row', () => {
    // Even stale reducer state cannot show Running beside an existing Say:
    // once a Say streams in, the header switches to the Say form and the
    // running tag rides `sayActive` only (missing flag → no tag).
    const running = stepsTurn();
    running.progressActive = true;
    mount([running, { kind: 'text', role: 'assistant', text: 'Say started' }]);
    expect(screen.queryByText('running')).toBeNull();
    expect(screen.getByText('Say(2 steps):')).toBeTruthy();
  });

  it('keeps the running tag ON the Say row while sayActive — ladder FOLDED (12px gap)', () => {
    const streaming = stepsTurn();
    mount([
      { ...streaming, sayStreaming: true },
      { kind: 'text', role: 'assistant', text: 'partial answer line one\nmore below' },
    ]);
    const tag = screen.getByText('running').closest('.oc-tui-running');
    expect(tag).toBeTruthy();
    expect(tag.style.marginLeft).toBe('12px');
    expect(screen.getByText('Say(2 steps): partial answer line one')).toBeTruthy();
    expect(screen.queryByText('error')).toBeNull();
    // TUI parity: Say's first chunk settles the ladder — the running tag
    // rides the Say row while the steps stay folded under it.
    expect(screen.queryByText(/Step\(1\)/)).toBeNull();
    expect(screen.queryByText(/Function call/)).toBeNull();
  });

  it('shows the Say-row error tag once running settles and a call failed', () => {
    const errored = stepsTurn();
    errored.steps[0].calls[0].isError = true;
    mount([errored, { kind: 'text', role: 'assistant', text: 'finished with a failure' }]);
    expect(screen.getByText('Say(2 steps):')).toBeTruthy();
    expect(screen.getByText('error')).toBeTruthy();
    expect(screen.queryByText('running')).toBeNull();
  });

  it('a hand-built turn with no progress flag and no open call stays folded (running is derived, not the stream status)', () => {
    const streaming = {
      kind: 'steps',
      role: 'assistant',
      steps: [{ thinking: 'planning the next call', calls: [] }],
    };
    mount([streaming]);
    expect(screen.getByText('1 Step')).toBeTruthy();
    expect(screen.queryByText(/Step\(1\)/)).toBeNull();
    expect(screen.queryByText('💭 Thinking')).toBeNull();
    expect(screen.queryByText('planning the next call')).toBeNull();
  });

  it('starts collapsed after streaming settles as well', () => {
    const settled = {
      kind: 'steps',
      role: 'assistant',
      steps: [{
        thinking: 'settled round',
        calls: [
          { kind: 'tool', role: 'assistant', id: 'z', name: 'bash', input: 'x', output: 'y', isError: false, durationMs: 5, startedAt: 0 },
        ],
      }],
    };
    mount([settled]);
    expect(screen.getByText('1 Step')).toBeTruthy();
    expect(screen.queryByText(/Step\(1\)/)).toBeNull();
    expect(screen.queryByText('settled round')).toBeNull();
    expect(screen.queryByText('💭 Thinking')).toBeNull();
    expect(screen.queryByText(/Function call/)).toBeNull();
  });

  it('shows the error tag on the group row (and on the failed step once expanded)', () => {
    const errored = stepsTurn();
    errored.steps[0].calls[0].isError = true;
    mount([errored]);
    // Zero clicks: only the group-row tag is in the document.
    expect(screen.getByText('error')).toBeTruthy();
    expect(screen.queryByText('running')).toBeNull();
    fireEvent.click(screen.getByText('2 Steps'));
    // Step(1) carries the failed call → its own red tag next to the label.
    expect(screen.getAllByText('error').length).toBe(2);
  });

  it('reveals every function-call row only after the aggregate opens', () => {
    const one = {
      kind: 'steps',
      role: 'assistant',
      steps: [{
        thinking: '',
        calls: [
          { kind: 'tool', role: 'assistant', id: 'a', name: 'bash', input: 'x', output: 'y', isError: false, durationMs: 10, startedAt: 0 },
          { kind: 'tool', role: 'assistant', id: 'b', name: 'read', input: 'x', output: 'y', isError: false, durationMs: 10, startedAt: 0 },
        ],
      }],
    };
    mount([one]);
    expect(screen.getByText('1 Step')).toBeTruthy();
    expect(screen.queryByText(/1 Steps/)).toBeNull();
    fireEvent.click(screen.getByText('1 Step'));
    fireEvent.click(screen.getByText(/Step\(1\)/));
    expect(screen.getByText('2 Function calls')).toBeTruthy();
    expect(screen.queryByText('bash')).toBeNull();
    expect(screen.queryByText('read')).toBeNull();
    fireEvent.click(screen.getByText('2 Function calls'));
    expect(screen.getByText('bash')).toBeTruthy();
    expect(screen.getByText('read')).toBeTruthy();
  });

  it('renders the subagent section above the ladder/Say pair inside ONE bubble', () => {
    // TUI parity (chat_steps.rs render_order): the subagent block absorbed
    // between the ladder and its Say is HOISTED above the pair — the section
    // never cuts through the Say, and the pair's own header row (`2 Steps`
    // once done, `2 Steps: <preview>` + running tag while sayActive) stays
    // contiguous with the Say body. The section wrapper carries the blank
    // line the TUI inserts between a subagent section and the Say below it
    // (jsdom has no layout, so the bottom margin is the contract).
    const subagent = {
      kind: 'subagent', id: 'sa1', name: 'explore', prompt: 'look', childSessionId: 'c1',
      status: 'done', ok: true, summary: 'found 3 files', events: [], usage: null, startedAt: 0,
    };
    const precedes = (a, b) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    const sectionWrapper = (row) => {
      for (let el = row; el; el = el.parentElement) {
        if (el.style && el.style.marginBottom === '8px') return el;
      }
      return null;
    };
    const done = mount([stepsTurn(), subagent, { kind: 'text', role: 'assistant', text: 'final answer' }]);
    expect(done.container.querySelectorAll('.ant-bubble')).toHaveLength(1);
    const group = screen.getByText('Say(2 steps):');
    const block = screen.getByText(/🤖 explore · done/);
    const say = done.container.querySelector('.md-body');
    expect(say.textContent).toContain('final answer');
    expect(precedes(block, group)).toBeTruthy();
    expect(precedes(group, say)).toBeTruthy();
    const wrapper = sectionWrapper(block);
    expect(wrapper).toBeTruthy();
    expect(precedes(wrapper, group)).toBeTruthy();

    // Streaming window: same order with the running tag on the Say row — the
    // block sits ABOVE that row and the raw preview body stays below it, so
    // the section does not move when the Say seals.
    cleanup();
    const streaming = mount([
      { ...stepsTurn(), sayStreaming: true },
      subagent,
      { kind: 'text', role: 'assistant', text: 'partial answer line one\nmore below' },
    ]);
    expect(streaming.container.querySelectorAll('.ant-bubble')).toHaveLength(1);
    const sayRow = screen.getByText('Say(2 steps): partial answer line one');
    expect(screen.getByText('running')).toBeTruthy();
    const streamingBlock = screen.getByText(/🤖 explore · done/);
    expect(precedes(streamingBlock, sayRow)).toBeTruthy();
    expect(precedes(streamingBlock, screen.getByText('more below'))).toBeTruthy();
    expect(precedes(sayRow, screen.getByText('more below'))).toBeTruthy();
  });

  it('hoists the subagent section above a whitespace-only Say (TUI opens the Say block on the first delta)', () => {
    // TUI parity (chat_stream.rs): ANY TextDelta opens the Say block, so
    // `[ladder, subagent, Say("")]` already hoists the section there. The
    // lead therefore ends at the first text part regardless of its content;
    // only a Say with NO text part yet keeps the section below the header
    // (the TUI has no Say block to pair with either).
    const subagent = {
      kind: 'subagent', id: 'sa1', name: 'explore', prompt: 'look', childSessionId: 'c1',
      status: 'done', ok: true, summary: 'found 3 files', events: [], usage: null, startedAt: 0,
    };
    const precedes = (a, b) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    const whitespace = mount([stepsTurn(), subagent, { kind: 'text', role: 'assistant', text: '\n' }]);
    expect(precedes(screen.getByText(/🤖 explore · done/), screen.getByText('2 Steps'))).toBeTruthy();
    cleanup();
    // No Say part at all: block order, the section stays below the header.
    const pending = mount([stepsTurn(), subagent]);
    expect(precedes(screen.getByText('2 Steps'), screen.getByText(/🤖 explore · done/))).toBeTruthy();
  });

  it('renders `N Steps + Say` as one visual Turn bubble', () => {
    const { container } = mount([
      stepsTurn(),
      { kind: 'text', role: 'assistant', text: 'all done here\nand the details follow' },
    ]);
    expect(container.querySelectorAll('.ant-bubble')).toHaveLength(1);
    // The completed Say keeps its full Markdown body below the step header.
    const group = screen.getByText('Say(2 steps):');
    const say = container.querySelector('.md-body');
    expect(say.textContent).toContain('and the details follow');
    expect(group.compareDocumentPosition(say) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});

describe('turn live region (below the list, inside the transcript scroll flow)', () => {
  // The ladder is user-controlled and folded by default: antd keeps closed
  // panels mounted once opened, so folded state is asserted through the
  // item's active class — never through text absence alone. The TURN LIVE
  // REGION rides the SAME scrollbar as the transcript (chat.jsx mounts it
  // in the scroll container, right after the list — never inside a bubble,
  // never inside the ladder) and is rendered while the turn runs — gated
  // only on running state, never on any ladder's disclosure (TUI parity
  // with chat_live_turn.rs).
  const itemActive = (matcher) => screen.getByText(matcher)
    .closest('.ant-collapse-item').classList.contains('ant-collapse-item-active');
  const summaryHeader = (matcher) => screen.getByText(matcher).closest('.ant-collapse-header');
  const runningTurn = () => {
    const turn = stepsTurn();
    turn.progressActive = true;
    turn.steps[1].thinking = 'reading the entrypoint';
    return turn;
  };

  it('running turn streams the last step in the live region below the list, not in a bubble', () => {
    mountWithLiveRegion([runningTurn()]);
    // TUI chat_steps.rs::settled_steps parity: the in-flight LAST step
    // lives only in the live region, so the folded row counts the settled
    // steps (2 - 1) and keeps its own running tag.
    expect(itemActive('1 Step')).toBe(false);
    expect(screen.queryByText('2 Steps')).toBeNull();
    expect(within(summaryHeader('1 Step')).getByText('running')).toBeTruthy();
    // The LAST step's header + thinking + call row stream in the LIVE
    // REGION without a click; the transcript keeps ONLY the folded ladder.
    const region = screen.getByText('reading the entrypoint')
      .closest('[data-turn-live-region]');
    expect(region).toBeTruthy();
    expect(within(region).getByText('read')).toBeTruthy();
    expect(within(region).queryByText(/Step\(/)).toBeNull();
    expect(within(region).queryByText('look at the repo first')).toBeNull();
    expect(screen.queryByText('look at the repo first')).toBeNull();
    // The region is NOT inside any transcript bubble.
    expect(region.closest('.ant-bubble')).toBeNull();
    // The region sits AFTER the transcript's summary row in document order.
    const summary = screen.getByText('1 Step');
    const liveRow = screen.getByText('reading the entrypoint');
    expect(summary.compareDocumentPosition(liveRow) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('the streaming header is expanded by default and leads the running step body', () => {
    mountWithLiveRegion([runningTurn()]);
    const toggle = screen.getByText('> streaming');
    expect(toggle.closest('[data-turn-live-toggle]')).toBe(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(screen.queryByText('▸ streaming')).toBeNull();
    // The retired glyph label must never come back.
    expect(screen.queryByText('⬥ live')).toBeNull();
    const body = screen.getByText('reading the entrypoint')
      .closest('[data-turn-live-body]');
    expect(body).toBeTruthy();
    expect(body.style.display).not.toBe('none');
    expect(within(body).getByText('read')).toBeTruthy();
  });

  it('clicking the streaming header collapses to ▸ streaming and hides the mounted body', () => {
    const mounted = mountWithLiveRegion([runningTurn()]);
    const body = mounted.container.querySelector('[data-turn-live-body]');
    expect(body.textContent).toContain('reading the entrypoint');
    fireEvent.click(screen.getByText('> streaming'));
    const toggle = screen.getByText('▸ streaming');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(screen.queryByText('> streaming')).toBeNull();
    expect(mounted.container.querySelector('[data-turn-live-body]')).toBe(body);
    expect(body.style.display).toBe('none');
    expect(body.textContent).toContain('reading the entrypoint');
  });

  it('re-expanding keeps a call row that was open before the collapse', () => {
    mountWithLiveRegion([runningTurn()]);
    fireEvent.click(screen.getByText('read'));
    const callItem = screen.getByText('read').closest('.ant-collapse-item');
    expect(callItem.classList.contains('ant-collapse-item-active')).toBe(true);
    expect(screen.getByText(/src\/main\.rs/)).toBeTruthy();

    fireEvent.click(screen.getByText('> streaming'));
    expect(screen.getByText('▸ streaming')).toBeTruthy();
    fireEvent.click(screen.getByText('▸ streaming'));
    expect(screen.getByText('> streaming')).toBeTruthy();
    const restored = screen.getByText('read').closest('.ant-collapse-item');
    expect(restored).toBe(callItem);
    expect(restored.classList.contains('ant-collapse-item-active')).toBe(true);
    expect(screen.getByText(/src\/main\.rs/)).toBeTruthy();
  });

  it('Ctrl+L collapses the live region and streaming rerenders keep it collapsed', () => {
    const mounted = mountWithLiveRegion([runningTurn()]);
    fireEvent.keyDown(window, { key: 'l', ctrlKey: true });
    expect(screen.getByText('▸ streaming')).toBeTruthy();
    expect(screen.queryByText('> streaming')).toBeNull();

    const still = runningTurn();
    still.steps[1].calls[0].output = 'still streaming after Ctrl+L';
    rerenderWithLiveRegion(mounted, [still]);
    expect(screen.getByText('▸ streaming')).toBeTruthy();
    expect(screen.queryByText('> streaming')).toBeNull();
    expect(mounted.container.querySelector('[data-turn-live-body]').style.display).toBe('none');
  });

  it('settle clears the region and the next running turn starts expanded', () => {
    const mounted = mountWithLiveRegion([runningTurn()]);
    fireEvent.click(screen.getByText('> streaming'));
    expect(screen.getByText('▸ streaming')).toBeTruthy();

    rerenderWithLiveRegion(mounted, [stepsTurn()]);
    expect(mounted.container.querySelector('[data-turn-live-region]')).toBeNull();

    const next = runningTurn();
    next.steps[1].thinking = 'next turn reasoning';
    rerenderWithLiveRegion(mounted, [stepsTurn(), next]);
    const toggle = screen.getByText('> streaming');
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(screen.queryByText('▸ streaming')).toBeNull();
    expect(screen.getByText('next turn reasoning')).toBeTruthy();
  });

  it('live region advances to the newest step while the ladder stays folded', () => {
    const mounted = mountWithLiveRegion([runningTurn()]);
    expect(screen.getByText('reading the entrypoint')).toBeTruthy();
    const grown = runningTurn();
    grown.steps.push({
      thinking: 'fresh reasoning',
      calls: [{
        kind: 'tool', role: 'assistant', id: 'c1', name: 'grep',
        input: 'pattern', output: null, isError: false, durationMs: 0, startedAt: 0,
      }],
    });
    rerenderWithLiveRegion(mounted, [grown]);
    // The freshly opened in-flight step stays out of the folded count too.
    expect(screen.getByText('2 Steps')).toBeTruthy();
    expect(screen.queryByText('3 Steps')).toBeNull();
    expect(itemActive('2 Steps')).toBe(false);
    const region = screen.getByText('fresh reasoning')
      .closest('[data-turn-live-region]');
    expect(within(region).getByText('grep')).toBeTruthy();
    expect(within(region).queryByText(/Step\(/)).toBeNull();
    // Only the LAST step streams: the previous one folded away.
    expect(within(region).queryByText('reading the entrypoint')).toBeNull();
  });

  it('streams the running step via the open-call fallback without a progress flag', () => {
    const fallback = stepsTurn();
    fallback.steps[1].thinking = 'reading the entrypoint';
    fallback.steps[1].calls[0].output = null;
    mountWithLiveRegion([fallback]);
    // Same settled-steps count through the fallback (2 - 1).
    expect(itemActive('1 Step')).toBe(false);
    expect(screen.queryByText('2 Steps')).toBeNull();
    expect(screen.getByText('reading the entrypoint')).toBeTruthy();
    expect(screen.getByText('read')).toBeTruthy();
  });

  it('streaming Say rides the transcript flow BELOW the list — never inside the live region', () => {
    // The Say STREAMS in the transcript scroll flow (chat.jsx's sibling
    // block): RAW text, NO 💬 Say marker (banned from live surfaces), with
    // no running steps turn at all the region renders NOTHING.
    mountWithLiveRegion([], 'streaming answer');
    expect(screen.getByText('streaming answer')).toBeTruthy();
    expect(screen.getByText('streaming answer').closest('[data-turn-streaming-say]')).toBeTruthy();
    expect(screen.queryByText('💬 Say')).toBeNull();
    // No running steps turn → no region at all (steps only, never Say).
    expect(screen.queryByText('⬥ live')).toBeNull();
    expect(screen.queryByText('> streaming')).toBeNull();
    expect(screen.queryByText('▸ streaming')).toBeNull();
    expect(document.querySelector('.oc-tui-tool-collapse')).toBeNull();
    expect(screen.queryByText('💭 Thinking')).toBeNull();
  });

  it('a streaming Say RETIRES the running ladder and the region — only the Say block stays in the flow', () => {
    // TUI chat_flatten.rs parity: while the follower Say streams the whole
    // ladder folds away (zero rows → its empty bubble drops too) and the
    // region clears in the same frame (chat_live_turn.rs). Steps ONLY:
    // neither the Say text nor the 💬 Say marker ever enters a region.
    // Full lifecycle coverage: ladderRetire.dom.test.jsx.
    const { container } = mountWithLiveRegion([runningTurn()], 'answering while the call runs');
    expect(screen.getByText('answering while the call runs').closest('[data-turn-streaming-say]')).toBeTruthy();
    expect(container.querySelector('[data-turn-live-region]')).toBeNull();
    expect(screen.queryByText('reading the entrypoint')).toBeNull();
    expect(screen.queryByText('read')).toBeNull();
    expect(screen.queryByText('1 Step')).toBeNull();
    expect(screen.queryByText('2 Steps')).toBeNull();
    expect(screen.queryByText('running')).toBeNull();
    expect(screen.queryByText('💬 Say')).toBeNull();
  });

  it('the region ignores a leftover `say` prop — steps only, no Say marker anywhere', () => {
    const { container } = render(<TurnLiveRegion turns={[runningTurn()]} say="leftover say text" />);
    const region = container.querySelector('[data-turn-live-region]');
    expect(region).toBeTruthy();
    expect(within(region).getByText('reading the entrypoint')).toBeTruthy();
    expect(within(region).queryByText('leftover say text')).toBeNull();
    expect(container.textContent).not.toContain('leftover say text');
    expect(container.textContent).not.toContain('💬 Say');
  });

  it('settle clears the live region and the ladder stays folded', () => {
    const mounted = mountWithLiveRegion([runningTurn()]);
    expect(screen.getByText('reading the entrypoint')).toBeTruthy();
    // Say begins: ladder + region retire, only the Say block remains.
    rerenderWithLiveRegion(mounted, [runningTurn()], 'partial answer');
    expect(screen.getByText('partial answer')).toBeTruthy();
    expect(screen.queryByText('reading the entrypoint')).toBeNull();
    expect(screen.queryByText('1 Step')).toBeNull();
    // Terminal settle: the turns settled AND pendingSay flushed — the Say
    // block leaves the transcript flow (it lands as a message in the list)
    // and the region empties completely: steps only, cleared on settle.
    rerenderWithLiveRegion(mounted, [stepsTurn()]);
    expect(itemActive('2 Steps')).toBe(false);
    expect(screen.queryByText(/Step\(2\)/)).toBeNull();
    expect(screen.queryByText('reading the entrypoint')).toBeNull();
    expect(screen.queryByText('read')).toBeNull();
    expect(screen.queryByText('running')).toBeNull();
    expect(screen.queryByText('⬥ live')).toBeNull();
    expect(screen.queryByText('> streaming')).toBeNull();
    expect(screen.queryByText('▸ streaming')).toBeNull();
    expect(screen.queryByText('💬 Say')).toBeNull();
    expect(screen.queryByText('partial answer')).toBeNull();
  });

  it('opening the ladder keeps the live region and the open state survives streaming rerenders', () => {
    const mounted = mountWithLiveRegion([runningTurn()]);
    fireEvent.click(screen.getByText('1 Step'));
    expect(itemActive('1 Step')).toBe(true);
    // TWO SEPARATE AREAS coexisting: the ladder's own SETTLED Step(1) row
    // renders in the transcript bubble (the in-flight Step(2) is the live
    // region's alone — settled_steps parity) AND the pinned live region
    // outside it still streams the running step's rows (thinking + call,
    // NO step counter — nothing suppressed in either direction).
    expect(screen.getAllByText(/Step\(1\)/)).toHaveLength(1);
    expect(screen.queryByText(/Step\(2\)/)).toBeNull();
    const region = screen.getByText('reading the entrypoint')
      .closest('[data-turn-live-region]');
    expect(region).toBeTruthy();
    expect(within(region).getByText('read')).toBeTruthy();

    const still = runningTurn();
    still.steps[1].calls[0].output = 'updated streamed output';
    rerenderWithLiveRegion(mounted, [still]);
    // The user's open state survives the streaming rerender AND the live
    // region keeps streaming — no coupling in either direction.
    expect(itemActive('1 Step')).toBe(true);
    expect(screen.getAllByText(/Step\(1\)/)).toHaveLength(1);
    expect(screen.queryByText(/Step\(2\)/)).toBeNull();
    expect(screen.getByText('reading the entrypoint')).toBeTruthy();
    expect(screen.getByText('read')).toBeTruthy();
  });

  it('running tag appears on live region call rows, not on finished ones', () => {
    const running = runningTurn();
    running.steps[1].calls.push({
      kind: 'tool', role: 'assistant', id: 'c1', name: 'grep',
      input: 'pattern', output: null, isError: false, durationMs: 0, startedAt: 0,
    });
    mountWithLiveRegion([running]);
    // Two running texts now: the L0 summary tag and the open call row tag.
    expect(screen.getAllByText('running')).toHaveLength(2);
    // The live rows are the SAME ToolContent collapses as the ladder's L3;
    // the running tag rides the label row of the running call only.
    const grepRow = screen.getByText('grep').closest('.ant-collapse-item');
    expect(within(grepRow).getByText('running')).toBeTruthy();
    const readRow = screen.getByText('read').closest('.ant-collapse-item');
    expect(readRow.textContent).not.toContain('running');
  });

  it('live call rows render identical to the ladder L3 rows', () => {
    const running = runningTurn();
    running.steps[1].calls.push({
      kind: 'tool', role: 'assistant', id: 'c9', name: 'bash',
      input: 'DISTINCTIVE-LIVE-INPUT', output: null, isError: false, durationMs: 0, startedAt: 0,
    });
    mountWithLiveRegion([running]);
    // The running call renders the SAME 🔧 collapse row as the ladder's L3,
    // inside the live region — and its input is NOT visible until the user
    // opens the row (consistency with the ladder: nothing auto-expands).
    const region = screen.getByText('reading the entrypoint')
      .closest('[data-turn-live-region]');
    expect(region).toBeTruthy();
    const bashRow = screen.getByText('bash').closest('.ant-collapse-item');
    expect(region.contains(bashRow)).toBeTruthy();
    // TUI parity: collapsed call header shows WHAT ran inline, while result panel stays closed.
    expect(within(region).getByText('DISTINCTIVE-LIVE-INPUT')).toBeTruthy();
    expect(
      bashRow.classList.contains('ant-collapse-item-active'),
    ).toBe(false);
    fireEvent.click(screen.getByText('bash'));
    expect(within(region).getByText('执行中…')).toBeTruthy();
  });

  it('live call results stay collapsed until opened', () => {
    const running = runningTurn();
    running.steps[1].calls[0].output = 'SECRET-LIVE-OUT';
    mountWithLiveRegion([running]);
    // The call's result (and input) stay behind the DEFAULT-CLOSED
    // ToolContent collapse in the live region — ladder L3 parity; the
    // output is not in the DOM until the user opens the call's row.
    expect(screen.queryByText(/SECRET-LIVE-OUT/)).toBeNull();
    fireEvent.click(screen.getByText('read'));
    expect(screen.getByText(/SECRET-LIVE-OUT/)).toBeTruthy();
  });

  it('flat `tool` turns share the same per-call running tag while open', () => {
    mount([{
      kind: 'tool', role: 'assistant', id: 't1', name: 'task',
      input: '', output: null, isError: false, durationMs: 0, startedAt: 0,
    }]);
    expect(screen.getByText('task')).toBeTruthy();
    expect(screen.getByText('running')).toBeTruthy();
  });
});

describe('completed Say Markdown and streaming preview', () => {
  it('replaces the raw streaming preview with one semantic Markdown document on completion', () => {
    const say = { kind: 'text', role: 'assistant', text: '# Stream result\n\n**finished**' };
    const mounted = mount([{ ...stepsTurn(), sayStreaming: true }, say]);
    expect(screen.getByText('Say(2 steps): # Stream result')).toBeTruthy();
    expect(screen.queryByRole('heading', { name: 'Stream result' })).toBeNull();
    mounted.rerender(<TranscriptView turns={[stepsTurn(), say]} status="done" />);
    expect(screen.getByRole('heading', { name: 'Stream result' })).toBeTruthy();
    expect(screen.getAllByText('Stream result')).toHaveLength(1);
    expect(screen.getByText('finished').tagName).toBe('STRONG');
    expect(screen.queryByText('running')).toBeNull();
  });

  it('renders the complete Markdown document once with spacing below the ladder', () => {
    const { container } = mount([
      stepsTurn(),
      { kind: 'text', role: 'assistant', text: '# Result\n\n**Done**\n\n- first\n- second\n\n```js\nconst ok = true;\n```\n\n| key | value |\n| --- | --- |\n| status | good |\n\n[Open](https://example.com)' },
    ]);
    expect(screen.getByText('Say(2 steps):')).toBeTruthy();
    expect(screen.getByRole('heading', { name: 'Result', level: 1 })).toBeTruthy();
    expect(screen.getAllByText('Result')).toHaveLength(1);
    expect(screen.getByText('Done').tagName).toBe('STRONG');
    expect(container.querySelectorAll('.md-body li')).toHaveLength(2);
    expect(container.querySelector('pre code').textContent).toContain('const ok = true;');
    expect(container.querySelector('table td').textContent).toBe('status');
    expect(screen.getByRole('link', { name: 'Open' }).getAttribute('href')).toBe('https://example.com');
    expect(container.querySelector('.md-body').parentElement.className).toContain('oc-tui-say-body');
  });

  it('renders a completed one-line Say as Markdown without duplicating its text in the header', () => {
    const { container } = mount([stepsTurn(), { kind: 'text', role: 'assistant', text: '**all done here**' }]);
    expect(screen.getByText('Say(2 steps):')).toBeTruthy();
    expect(screen.getByText('all done here').tagName).toBe('STRONG');
    expect(container.textContent.split('all done here')).toHaveLength(2);
  });
});

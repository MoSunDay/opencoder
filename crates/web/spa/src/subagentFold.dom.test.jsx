// @vitest-environment jsdom
// Subagent fold DOM tests — the transcript-wide disclosure (TUI
// toggle_subagents parity, subagentFold.js): every subagent block header
// carries the ladder's shared ❯ / ▸ glyph (disclosureIcon, stepsBlock.jsx),
// the bodies stay hidden by default, and clicking ANY subagent header opens
// or closes ALL blocks of the transcript at once. Ctrl+L and the `⤒ 收起`
// link close them too (transcript.jsx collapseAll), while the [→ view]
// drill-in link leaves the disclosure alone. Mounted outside a transcript
// (no provider) a block falls back to its own toggle. Every 🤖 block is
// keyed by its tool-call id (bubbleItems.js subagentKey), so the
// block-local drill-in flag survives the done rebuild of the list. ./sse.js
// is module-mocked and ./api.js is mocked because sse.js consumes it (same
// pattern as subagentBlock.dom.test.jsx).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';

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
import { TranscriptView } from './transcript.jsx';
import { SubagentContent } from './subagentBlock.jsx';

const FIRST_TEXT = 'first child says hi';
const SECOND_TEXT = 'second child says hi';

const subagentTurn = (id, name, text) => ({
  kind: 'subagent',
  id,
  name,
  prompt: 'look around',
  childSessionId: 'child-' + id,
  status: 'done',
  ok: true,
  summary: 'found 3 files in ' + id,
  events: [
    { kind: 'text', role: 'assistant', text },
    { kind: 'tool', role: 'assistant', name: 'ls', input: '.', output: 'a.txt', isError: false, durationMs: 1 },
  ],
  usage: { input: 3, output: 4, total: 7, contextWindow: null },
  startedAt: 0,
});

const firstTurn = () => subagentTurn('sa1', 'explore', FIRST_TEXT);
const secondTurn = () => subagentTurn('sa2', 'review', SECOND_TEXT);

const mount = () => render(
  <TranscriptView
    turns={[firstTurn(), secondTurn()]}
    usage={null}
    status="done"
    error={null}
    emptyText="无"
  />,
);

/// Every collapse header of the mounted transcript, in DOM order (two
/// subagent blocks in these fixtures; nothing else collapses). The drill-in
/// modal (portaled to body) carries its own transcript — its tool rows are
/// collapse headers too — so it is excluded.
const headers = () => Array.from(document.querySelectorAll('.ant-collapse-header'))
  .filter((h) => !h.closest('.ant-modal'));

/// The disclosure glyph of one header: the expandIcon span's own text.
const glyphOf = (header) => within(header).getByText(/^[▸❯]$/).textContent;
const glyphs = () => headers().map(glyphOf);

/// Open state per header: antd toggles `ant-collapse-item-active` on the
/// item. A once-opened panel KEEPS its DOM when closed again, so the class —
/// not the absence of the text — is the closed signal.
const itemsActive = () => headers().map((h) => (
  h.closest('.ant-collapse-item').classList.contains('ant-collapse-item-active')
));

beforeEach(() => {
  openStreamMock.mockReset().mockReturnValue({ abort: abortMock });
  abortMock.mockReset();
});

afterEach(() => {
  cleanup();
});

describe('transcript-wide subagent disclosure', () => {
  it('renders the ▸ marker on every subagent block and hides child lines by default', () => {
    mount();
    expect(headers()).toHaveLength(2);
    expect(glyphs()).toEqual(['▸', '▸']);
    // The glyphs are the only ▸ in the transcript (no antd default arrow).
    expect(screen.getAllByText('▸')).toHaveLength(2);
    expect(screen.queryByText('❯')).toBeNull();
    expect(itemsActive()).toEqual([false, false]);
    expect(screen.queryByText(FIRST_TEXT)).toBeNull();
    expect(screen.queryByText(SECOND_TEXT)).toBeNull();
    // Closed-state summaries stand in for the hidden bodies.
    expect(screen.getByText('found 3 files in sa1')).toBeTruthy();
    expect(screen.getByText('found 3 files in sa2')).toBeTruthy();
  });

  it('clicking one subagent header toggles every subagent block open, then closed', () => {
    mount();
    fireEvent.click(headers()[0]);
    expect(glyphs()).toEqual(['❯', '❯']);
    expect(itemsActive()).toEqual([true, true]);
    expect(screen.getByText(FIRST_TEXT)).toBeTruthy();
    expect(screen.getByText(SECOND_TEXT)).toBeTruthy();
    // Open blocks drop the closed-state summary.
    expect(screen.queryByText('found 3 files in sa1')).toBeNull();
    expect(screen.queryByText('found 3 files in sa2')).toBeNull();
    // Clicking the OTHER header closes them all again — one state for all.
    fireEvent.click(headers()[1]);
    expect(glyphs()).toEqual(['▸', '▸']);
    expect(itemsActive()).toEqual([false, false]);
    expect(screen.getByText('found 3 files in sa1')).toBeTruthy();
    expect(screen.getByText('found 3 files in sa2')).toBeTruthy();
  });

  it('Ctrl+L collapses every subagent block', () => {
    mount();
    fireEvent.click(headers()[0]);
    expect(itemsActive()).toEqual([true, true]);
    fireEvent.keyDown(window, { key: 'l', ctrlKey: true });
    expect(glyphs()).toEqual(['▸', '▸']);
    expect(itemsActive()).toEqual([false, false]);
    // The epoch remount also drops the once-rendered bodies from the DOM.
    expect(screen.queryByText(FIRST_TEXT)).toBeNull();
    expect(screen.queryByText(SECOND_TEXT)).toBeNull();
  });

  it('⤒ 收起 collapses every subagent block', () => {
    mount();
    fireEvent.click(headers()[1]);
    expect(itemsActive()).toEqual([true, true]);
    fireEvent.click(screen.getByText('⤒ 收起'));
    expect(glyphs()).toEqual(['▸', '▸']);
    expect(itemsActive()).toEqual([false, false]);
    expect(screen.queryByText(FIRST_TEXT)).toBeNull();
    expect(screen.queryByText(SECOND_TEXT)).toBeNull();
  });

  it('the [→ view] drill-in link does not toggle the disclosure', () => {
    mount();
    fireEvent.click(screen.getAllByText('[→ view]')[0]);
    // The drill-in itself opens the child view: the block's live events
    // render directly (no replay stream) — inside the modal only.
    expect(openStreamMock).not.toHaveBeenCalled();
    const modal = document.querySelector('.ant-modal');
    expect(within(modal).getByText(/· 🤖 explore · done/)).toBeTruthy();
    expect(within(modal).getByText(FIRST_TEXT)).toBeTruthy();
    // …while every block stays closed: the modal is the only place the
    // child text shows, and the other block's body is not rendered at all.
    expect(glyphs()).toEqual(['▸', '▸']);
    expect(itemsActive()).toEqual([false, false]);
    expect(screen.getAllByText(FIRST_TEXT)).toHaveLength(1);
    expect(screen.queryByText(SECOND_TEXT)).toBeNull();
  });
});

describe('useSubagentFold without a provider', () => {
  it('falls back to a block-local toggle outside TranscriptView', () => {
    render(
      <>
        <SubagentContent turn={firstTurn()} />
        <SubagentContent turn={secondTurn()} />
      </>,
    );
    expect(glyphs()).toEqual(['▸', '▸']);
    fireEvent.click(headers()[0]);
    // Only the clicked block opens — there is no transcript to share with.
    expect(glyphs()).toEqual(['❯', '▸']);
    expect(itemsActive()).toEqual([true, false]);
    expect(screen.getByText(FIRST_TEXT)).toBeTruthy();
    expect(screen.queryByText(SECOND_TEXT)).toBeNull();
    fireEvent.click(headers()[0]);
    expect(glyphs()).toEqual(['▸', '▸']);
    expect(itemsActive()).toEqual([false, false]);
  });
});

describe('stable block identity across a done rebuild', () => {
  const modalRoot = () => document.querySelector('.ant-modal');
  const view = (turns) => (
    <TranscriptView turns={turns} usage={null} status="done" error={null} emptyText="无" />
  );

  it('keeps the open drill-in modal bound to the same block when the list re-folds', async () => {
    // Live list: the two blocks are standalone items right behind the echo.
    const { rerender } = render(view([
      { kind: 'text', role: 'user', text: 'look around' },
      firstTurn(),
      secondTurn(),
    ]));
    fireEvent.click(screen.getAllByText('[→ view]')[1]);
    await screen.findByText(/· 🤖 review · done/);
    expect(within(modalRoot()).getByText(SECOND_TEXT)).toBeTruthy();
    // done → reloadAfterDone rebuilds the list from the store snapshot. The
    // fold can place the blocks at OTHER positions than the live stream did
    // (an orphan think row lands in front of them here): position-keyed
    // blocks remounted, dropping the block-local `viewing` flag — the open
    // modal vanished or jumped to a different subagent.
    rerender(view([
      { kind: 'text', role: 'user', text: 'look around' },
      { kind: 'think', role: 'assistant', text: 'plan first' },
      firstTurn(),
      secondTurn(),
    ]));
    // Still the same open modal on the same subagent — no remount, so the
    // replay stream was never (re)opened for the live-events block.
    expect(document.querySelectorAll('.ant-modal')).toHaveLength(1);
    expect(within(modalRoot()).getByText(/· 🤖 review · done/)).toBeTruthy();
    expect(within(modalRoot()).getByText(SECOND_TEXT)).toBeTruthy();
    expect(within(modalRoot()).queryByText(FIRST_TEXT)).toBeNull();
    expect(openStreamMock).not.toHaveBeenCalled();
    // The transcript itself shows the shifted list (the think row in front
    // of the two blocks, which keep their headers).
    expect(screen.getByText('💭 Thinking')).toBeTruthy();
    expect(headers().filter((h) => h.textContent.includes('🤖'))).toHaveLength(2);
  });

  it('a block absorbed into an assistant turn keeps its open modal when the ladder re-folds', async () => {
    // Absorbed between the ladder and its Say (itemsFromTurns): the block is
    // a `say` part of the assistant-turn item, keyed by id inside it (the
    // standalone-item path above is where positions actually shift).
    const ladder = (extra) => ({ kind: 'steps', role: 'assistant', progressActive: false, steps: [{ thinking: extra ? 'plan' : '', calls: [{ kind: 'tool', name: 'ls', output: 'a', isError: false }] }] });
    const say = { kind: 'text', role: 'assistant', text: 'all set' };
    const { rerender } = render(view([
      { kind: 'text', role: 'user', text: 'look around' },
      ladder(false),
      firstTurn(),
      say,
    ]));
    fireEvent.click(screen.getByText('[→ view]'));
    await screen.findByText(/· 🤖 explore · done/);
    // The rebuilt fold changes the ladder ahead of the block: same id, same
    // block — the modal stays.
    rerender(view([
      { kind: 'text', role: 'user', text: 'look around' },
      ladder(true),
      firstTurn(),
      say,
    ]));
    expect(within(modalRoot()).getByText(/· 🤖 explore · done/)).toBeTruthy();
    expect(within(modalRoot()).getByText(FIRST_TEXT)).toBeTruthy();
    expect(openStreamMock).not.toHaveBeenCalled();
  });
});

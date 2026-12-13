// @vitest-environment jsdom
// Clear-context session gates on the web console — the DOM wiring of
// sessionGates.js (TUI parity: clear_confirm.rs + key_handler.rs running
// path + app_loop_confirm.rs expiry):
//   idle act   → the fold is refused (plan-only affordance), draft kept;
//   idle plan  → Enter arms the countdown (composer swallowed) — Esc 回撤
//                restores the draft verbatim, no POST;
//   window Enter → early fire MERGES the typed text (merge_typed);
//   expiry     → fires the armed rest WITHOUT the merge (confirm_tick), the
//                typed draft stays in the composer and the run stream opens;
//   fire re-checks the gate — a guard armed on plan refuses after the
//                session moved to act and restores the command text;
//   busy       → the clear text steers VERBATIM, a bare /plan is blocked
//                with the draft kept, /compact (menu row) is refused with
//                no POST and no stream reset.
import '../test/setup-dom.js';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { CLEAR_MODE_FLASH, COMPACT_BUSY_FLASH, MODE_BUSY_FLASH } from './sessionGates.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
const { openStreamMock } = vi.hoisted(() => ({ openStreamMock: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: openStreamMock }));

const nodes = [{ id: 'n1', name: 'n1', online: true, kinds: ['agent', 'operator'], snapshot: { ready: true } }];
const dialogs = [{ session_id: 's1', title: '已有会话', first_created_at: 1, last_created_at: 2 }];
const snapshot = { meta: { agent: 'act' }, messages: [] };
const CLEAR_CMD = '/act_clear_context';
const BANNER = '[clear] 5s 之后仅保留计划并执行…';

const notice = vi.fn();
const promptPosts = () => apiPost.mock.calls.filter(([p]) => p.endsWith('/prompt'));
const composer = (container) => container.querySelector('textarea.ant-sender-input');
const armedBar = (container) => container.querySelector('[aria-label="clear-confirm"]');
const clicked = (text) => notice.mock.calls.some(([n]) => n.text === text);

const pickNode = async () => {
  fireEvent.mouseDown(screen.getByLabelText('选择 Operator').closest('.ant-select'));
  const el = await waitFor(() => {
    const hit = document.querySelector('.oc-op-option[data-node-id="n1"]');
    if (!hit) throw new Error('wait n1');
    return hit.closest('.ant-select-item-option');
  });
  fireEvent.click(el);
};

const type = async (container, text) => {
  const input = composer(container);
  await waitFor(() => expect(input.disabled).toBe(false));
  fireEvent.change(input, { target: { value: text } });
};

const press = (container, key) => fireEvent.keyDown(composer(container), { key, keyCode: 13 });

const clickAgentSegment = (container, label) => {
  const btn = container.querySelector('.oc-status-mode-btn');
  expect(btn).toBeTruthy();
  const current = (container.querySelector('.oc-tui-mode-chip')?.textContent || '').replace(/^\[|\]$/g, '');
  if (current !== label) fireEvent.click(btn);
};

const openSession = async () => {
  const view = render(<ChatPanel onNotice={notice} />);
  await pickNode();
  fireEvent.click(await screen.findByText('已有会话'));
  await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/sessions/s1'));
  return view;
};

const switchTo = async (container, label) => {
  await act(async () => { clickAgentSegment(container, label); });
  await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/s1/agent', { value: label }));
};

/// Latch busy: the first prompt POSTs and the frameless mocked stream keeps
/// the drain open.
const latchBusy = async (container) => {
  await type(container, '第一条');
  press(container, 'Enter');
  await waitFor(() => expect(promptPosts()).toHaveLength(1));
  expect(promptPosts()[0][1]).toMatchObject({ prompt: '第一条', delivery: 'steer' });
};

/// Microtask flushes for promise chains asserted under fake timers
/// (waitFor's real-timer polling is unavailable once the clock is faked).
const flushAsync = async () => {
  for (let i = 0; i < 4; i += 1) await act(async () => { await Promise.resolve(); });
};

beforeEach(() => {
  vi.resetAllMocks();
  notice.mockReset();
  setState({ nodes: [] });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs };
    if (path === '/api/sessions/s1') return snapshot;
    if (path.endsWith('/seq')) return { seq: 0 };
    if (path.includes('/inputs')) return { inputs: [] };
    return {};
  });
  apiPost.mockImplementation(async (path) => (path === '/api/sessions' ? { id: 'agent-created' } : { ok: true }));
});

describe('idle clear-context gate', () => {
  it('refuses on an act session — flash, draft kept, no POST, no bar', async () => {
    const { container } = await openSession();
    await type(container, CLEAR_CMD);
    press(container, 'Enter');
    await waitFor(() => expect(clicked(CLEAR_MODE_FLASH)).toBe(true));
    expect(composer(container).value).toBe(CLEAR_CMD);
    expect(promptPosts()).toHaveLength(0);
    expect(armedBar(container)).toBeNull();
  });

  it('arms on plan — bar up, composer swallowed; Esc 回撤 restores the draft without a POST', async () => {
    const { container } = await openSession();
    await switchTo(container, 'plan');
    await type(container, CLEAR_CMD);
    press(container, 'Enter');
    expect(await screen.findByLabelText('clear-confirm')).toBeTruthy();
    expect(screen.getByText(BANNER)).toBeTruthy();
    expect(composer(container).value).toBe('');
    press(container, 'Escape');
    expect(armedBar(container)).toBeNull();
    expect(composer(container).value).toBe(CLEAR_CMD);
    expect(promptPosts()).toHaveLength(0);
  });

  it('Enter inside the window fires early with the typed text merged into the rest', async () => {
    const { container } = await openSession();
    await switchTo(container, 'plan');
    await type(container, CLEAR_CMD);
    press(container, 'Enter');
    await screen.findByLabelText('clear-confirm');
    await type(container, 'review the tree');
    press(container, 'Enter');
    await waitFor(() => expect(promptPosts()).toHaveLength(1));
    expect(promptPosts()[0]).toEqual(['/api/sessions/s1/prompt',
      { prompt: '/act_clear_context review the tree', delivery: 'steer', input_id: expect.stringMatching(/^input-/) }]);
    expect(armedBar(container)).toBeNull();
    // keepDraft: the window text rides along and stays in the composer.
    expect(composer(container).value).toBe('review the tree');
  });

  it('expiry fires the armed rest alone — the typed draft stays, the run stream opens', async () => {
    const { container } = await openSession();
    await switchTo(container, 'plan');
    vi.useFakeTimers();
    try {
      fireEvent.change(composer(container), { target: { value: CLEAR_CMD } });
      press(container, 'Enter');
      expect(armedBar(container)).toBeTruthy();
      fireEvent.change(composer(container), { target: { value: '过期后留在输入框' } });
      await act(async () => { vi.advanceTimersByTime(5200); });
      await flushAsync();
      expect(promptPosts()).toEqual([['/api/sessions/s1/prompt',
        { prompt: CLEAR_CMD, delivery: 'steer', input_id: expect.stringMatching(/^input-/) }]]);
      expect(openStreamMock).toHaveBeenCalled();
      expect(composer(container).value).toBe('过期后留在输入框');
      expect(armedBar(container)).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it('fire re-checks the gate — armed on plan, refused after a move to act, command text restored', async () => {
    const { container } = await openSession();
    await switchTo(container, 'plan');
    vi.useFakeTimers();
    try {
      fireEvent.change(composer(container), { target: { value: CLEAR_CMD } });
      press(container, 'Enter');
      expect(armedBar(container)).toBeTruthy();
      // The idle direct switch is NOT gated — the session moves while armed.
      clickAgentSegment(container, 'act');
      await flushAsync();
      expect(apiPost).toHaveBeenCalledWith('/api/sessions/s1/agent', { value: 'act' });
      await act(async () => { vi.advanceTimersByTime(5200); });
      expect(clicked(CLEAR_MODE_FLASH)).toBe(true);
      expect(composer(container).value).toBe(CLEAR_CMD);
      expect(promptPosts()).toHaveLength(0);
      expect(armedBar(container)).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('busy session gate', () => {
  it('clear-context text steers verbatim — never armed, never refused', async () => {
    const { container } = await openSession();
    await latchBusy(container);
    await type(container, `${CLEAR_CMD} fold now`);
    press(container, 'Enter');
    await waitFor(() => expect(promptPosts()).toHaveLength(2));
    expect(promptPosts()[1]).toEqual(['/api/sessions/s1/prompt',
      { prompt: `${CLEAR_CMD} fold now`, delivery: 'steer', input_id: expect.stringMatching(/^input-/) }]);
    expect(armedBar(container)).toBeNull();
    expect(clicked(MODE_BUSY_FLASH) || clicked(CLEAR_MODE_FLASH)).toBe(false);
  });

  it('bare /plan while busy is blocked — flash, draft kept, no POST', async () => {
    const { container } = await openSession();
    await latchBusy(container);
    await type(container, '/plan');
    press(container, 'Enter');
    await waitFor(() => expect(clicked(MODE_BUSY_FLASH)).toBe(true));
    expect(composer(container).value).toBe('/plan');
    expect(promptPosts()).toHaveLength(1);
    expect(apiPost.mock.calls.some(([p]) => p.endsWith('/agent'))).toBe(false);
  });

  it('/compact while busy is refused from the menu row — no POST, no stream reset', async () => {
    const { container } = await openSession();
    await latchBusy(container);
    const streams = () => openStreamMock.mock.calls.length;
    await type(container, '/com');
    fireEvent.click(container.querySelector('[data-cmd="/compact"]'));
    await waitFor(() => expect(clicked(COMPACT_BUSY_FLASH)).toBe(true));
    expect(apiPost.mock.calls.some(([p]) => p.endsWith('/compact'))).toBe(false);
    expect(streams()).toBe(1); // only the original run stream — no reset
  });

  it('double Shift+Tab in plan mode skips the 5s countdown and fires immediately (TUI BackTab parity)', async () => {
    const { container } = await openSession();
    await switchTo(container, 'plan');
    await type(container, '保留计划执行');

    // 1st Shift+Tab arms 5s countdown without POSTing.
    fireEvent.keyDown(composer(container), { key: 'Tab', shiftKey: true });
    expect(await screen.findByLabelText('clear-confirm')).toBeTruthy();
    expect(screen.getByText(/Shift\+Tab 立即执行/)).toBeTruthy();
    expect(promptPosts()).toHaveLength(0);

    // Ctrl+Shift+Tab and key-repeat must NOT trigger early fire (TUI clear_confirm.rs parity).
    fireEvent.keyDown(composer(container), { key: 'Tab', shiftKey: true, ctrlKey: true });
    fireEvent.keyDown(composer(container), { key: 'Tab', shiftKey: true, repeat: true });
    expect(armedBar(container)).toBeTruthy();
    expect(promptPosts()).toHaveLength(0);

    // Typing extra tail inside the window + 2nd Shift+Tab fires immediately (mergeTyped supersedes rest).
    await type(container, '补充说明');
    fireEvent.keyDown(composer(container), { key: 'Tab', shiftKey: true });
    await waitFor(() => expect(promptPosts()).toHaveLength(1));
    expect(promptPosts()[0]).toEqual(['/api/sessions/s1/prompt',
      { prompt: '/act_clear_context 补充说明', delivery: 'steer', input_id: expect.stringMatching(/^input-/) }]);
    expect(armedBar(container)).toBeNull();
  });

  it('rapid back-to-back double Shift+Tab and window-level Shift+Tab both fire immediately', async () => {
    localStorage.clear();
    openStreamMock.mockImplementation((_url, { onEvent }) => {
      queueMicrotask(() => onEvent({ event: 'done', data: {} }));
      return { abort: vi.fn() };
    });
    const { container } = await openSession();
    await switchTo(container, 'plan');
    await type(container, '快速双击执行');

    // Two synchronous Shift+Tab presses before React re-renders fire immediately via armedRef.
    fireEvent.keyDown(composer(container), { key: 'Tab', shiftKey: true });
    fireEvent.keyDown(composer(container), { key: 'Tab', shiftKey: true });
    await waitFor(() => expect(promptPosts()).toHaveLength(1));
    expect(promptPosts()[0][1]).toMatchObject({ prompt: '/act_clear_context 快速双击执行', delivery: 'steer' });
    expect(armedBar(container)).toBeNull();

    // Window-level fallback when focus is outside composer while armed.
    await type(container, '');
    fireEvent.keyDown(composer(container), { key: 'Tab', shiftKey: true });
    expect(await screen.findByLabelText('clear-confirm')).toBeTruthy();
    fireEvent.keyDown(window, { key: 'Tab', shiftKey: true });
    await waitFor(() => expect(promptPosts()).toHaveLength(2));
    expect(promptPosts()[1][1]).toMatchObject({ prompt: CLEAR_CMD, delivery: 'steer' });
    expect(armedBar(container)).toBeNull();
  });
});

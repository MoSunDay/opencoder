// @vitest-environment jsdom
// TUI-aligned /agent#chat UX & keyboard contract:
//   - No explicit 新建对话 / 新建 or 排队 buttons; submitting creates naturally, /new resets;
//   - Attachment trigger lives inside the right-hand submit capsule (.oc-composer-submit-group);
//   - Welcome stage offers 1-tap online node pills and disappears on first submit;
//   - Ctrl+T toggles act/plan, Shift+Tab switches act->plan and arms clear-confirm in plan;
//   - Double Esc while busy hard-interrupts; /stop interrupts;
//   - Command popover supports ArrowDown/ArrowUp/Enter/Tab/Esc + #file completion on desktop;
//   - ↑/↓ recalls prompt history and restores the unsent draft;
//   - Busy + non-empty input renders both Stop and Steer-Send inside the submit capsule.
import '../test/setup-dom.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { ChatPanel } from '../chat.jsx';
import { NARROW_SCREEN_QUERY } from '../ui/useMediaQuery.js';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { openStream } from '../sse.js';
import { MODE_BUSY_FLASH } from './sessionGates.js';
import {
  isCursorOnFirstLine,
  isCursorOnLastLine,
  pushPromptHistory,
  stepPromptHistory,
} from './useTuiComposerKeys.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPatch: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

function mockNarrow(isNarrow) {
  return vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({
    matches: isNarrow && query === NARROW_SCREEN_QUERY,
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  }));
}

const twoNodes = [
  { id: 'n1', name: 'node02', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } },
  { id: 'n2', name: 'node04', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } },
];
const singleNode = [twoNodes[1]];

function setupApi(nodes = singleNode) {
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.includes('/dialogs')) return { dialogs: [] };
    if (path.startsWith('/api/skills')) return { skills: [{ name: 'debug', description: '排查日志' }] };
    if (path.startsWith('/api/agents')) return { agents: [] };
    if (path.startsWith('/api/workspace/files')) return { files: ['crates/web/src/html.rs'] };
    if (path.endsWith('/seq')) return { seq: 1 };
    if (path.includes('/inputs?')) return { inputs: [] };
    return {};
  });
  apiPost.mockImplementation(async (path) => (path === '/api/sessions' ? { id: 'operator-new' } : { ok: true }));
}

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  setState({ nodes: [], identity: { name: 'admin', role: 'admin' } });
  setupApi();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('pure prompt history & cursor helpers', () => {
  it('detects first/last lines and steps history while preserving unsent draft', () => {
    expect(isCursorOnFirstLine('abc\ndef', 2)).toBe(true);
    expect(isCursorOnFirstLine('abc\ndef', 5)).toBe(false);
    expect(isCursorOnLastLine('abc\ndef', 5)).toBe(true);
    expect(isCursorOnLastLine('abc\ndef', 1)).toBe(false);

    let hist = pushPromptHistory([], 'first task');
    hist = pushPromptHistory(hist, 'first task'); // consecutive dupe skipped
    hist = pushPromptHistory(hist, 'second task');
    expect(hist).toEqual(['first task', 'second task']);

    const s1 = stepPromptHistory(hist, { index: null, savedDraft: '' }, -1, 'live draft');
    expect(s1).toEqual({ nextState: { index: 1, savedDraft: 'live draft' }, nextInput: 'second task' });
    const s2 = stepPromptHistory(hist, s1.nextState, -1, s1.nextInput);
    expect(s2.nextInput).toBe('first task');
    const s3 = stepPromptHistory(hist, s2.nextState, 1, s2.nextInput);
    expect(s3.nextInput).toBe('second task');
    const s4 = stepPromptHistory(hist, s3.nextState, 1, s3.nextInput);
    expect(s4).toEqual({ nextState: { index: null, savedDraft: '' }, nextInput: 'live draft' });
  });
});

describe('/agent#chat human-friendly UI & TUI parity', () => {
  it('omits 新建对话 and 排队 buttons, places attachment trigger inside submit capsule, and offers 1-tap node pills', async () => {
    mockNarrow(false);
    setupApi(twoNodes);
    const { container } = render(<ChatPanel />);

    // Multi-node fresh visit: 1-tap node pills in welcome stage, no 新建对话 / 排队 buttons.
    const node04Pill = await screen.findByRole('button', { name: 'node04' });
    expect(screen.queryByRole('button', { name: /新建/ })).toBeNull();
    expect(screen.queryByRole('button', { name: /排队/ })).toBeNull();

    // Attachment button sits inside the same right-hand submit capsule as the Send button.
    const submitGroup = container.querySelector('.oc-composer-submit-group');
    expect(submitGroup).toBeTruthy();
    expect(submitGroup.querySelector('.oc-chat-attach-btn')).toBeTruthy();
    expect(submitGroup.querySelector('.oc-chat-send-btn')).toBeTruthy();
    expect(container.querySelector('.ant-sender-prefix .oc-chat-attach-btn')).toBeNull();
    expect(container.querySelector('.oc-composer-prompt')?.textContent).toBe('❯');

    // Clicking the 1-tap node pill selects node04 and enables the composer immediately.
    fireEvent.click(node04Pill);
    const textarea = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(textarea.disabled).toBe(false));
    expect(screen.getByText('输入任务即可开始对话')).toBeTruthy();
  });

  it('mobile: removes both + 新建 topbar button and 排队 quick chip while keeping attach inside submit group', async () => {
    mockNarrow(true);
    const { container } = render(<ChatPanel />);
    const textarea = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(textarea.disabled).toBe(false));

    expect(screen.queryByRole('button', { name: /新建/ })).toBeNull();
    expect(screen.queryByRole('button', { name: /排队/ })).toBeNull();
    const submitGroup = container.querySelector('.oc-composer-submit-group');
    expect(submitGroup.querySelector('.oc-chat-attach-btn')).toBeTruthy();
    expect(submitGroup.querySelector('.oc-chat-send-btn')).toBeTruthy();
  });

  it('supports Ctrl+T mode toggle, Shift+Tab plan-clear arm, and /new reset', async () => {
    mockNarrow(false);
    const { container } = render(<ChatPanel />);
    const textarea = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(textarea.disabled).toBe(false));

    // Ctrl+T toggles act -> plan
    fireEvent.keyDown(textarea, { key: 't', ctrlKey: true });
    await waitFor(() => expect(container.querySelector('.ant-segmented[aria-label="agent 切换"] .ant-segmented-item-selected')?.textContent).toBe('plan'));

    // Shift+Tab in plan mode arms 5s clear-context countdown with composer draft; Esc restores draft
    fireEvent.change(textarea, { target: { value: 'execute the plan' } });
    fireEvent.keyDown(textarea, { key: 'Tab', shiftKey: true });
    expect(await screen.findByText(/仅保留计划并执行/)).toBeTruthy();
    expect(textarea.value).toBe('');
    fireEvent.keyDown(textarea, { key: 'Escape' });
    await waitFor(() => expect(textarea.value).toBe('execute the plan'));

    // Ctrl+T toggles plan -> act, Shift+Tab in act switches non-destructively to plan
    fireEvent.keyDown(textarea, { key: 't', ctrlKey: true });
    await waitFor(() => expect(container.querySelector('.ant-segmented[aria-label="agent 切换"] .ant-segmented-item-selected')?.textContent).toBe('act'));
    fireEvent.keyDown(textarea, { key: 'Tab', shiftKey: true });
    await waitFor(() => expect(container.querySelector('.ant-segmented[aria-label="agent 切换"] .ant-segmented-item-selected')?.textContent).toBe('plan'));

    // Switch back to act, submit naturally creates session, then /new resets cleanly
    fireEvent.keyDown(textarea, { key: 't', ctrlKey: true });
    await waitFor(() => expect(container.querySelector('.ant-segmented[aria-label="agent 切换"] .ant-segmented-item-selected')?.textContent).toBe('act'));

    // Complete first session synchronously by emitting done frame
    openStream.mockImplementation((_url, { onEvent }) => {
      queueMicrotask(() => onEvent({ event: 'done', data: {} }));
      return { abort: vi.fn() };
    });
    fireEvent.change(textarea, { target: { value: 'first task' } });
    fireEvent.click(container.querySelector('.oc-chat-send-btn'));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', expect.objectContaining({ prompt: 'first task' })));
    await waitFor(() => expect(container.querySelector('li.ant-conversations-item-active')).toBeTruthy());

    // /new returns to blank new-task state
    fireEvent.change(textarea, { target: { value: '/new' } });
    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 13 });
    await waitFor(() => expect(container.querySelector('li.ant-conversations-item-active')).toBeNull());
    expect(screen.getByText('输入任务即可开始对话')).toBeTruthy();
  });

  it('supports desktop command popover ↑↓/Enter/Esc + #file completion and prompt history ↑/↓', async () => {
    mockNarrow(false);
    openStream.mockImplementation((_url, { onEvent }) => {
      queueMicrotask(() => onEvent({ event: 'done', data: {} }));
      return { abort: vi.fn() };
    });
    const { container } = render(<ChatPanel />);
    const textarea = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(textarea.disabled).toBe(false));

    // #file completion works on desktop via keyboard Tab/Enter
    fireEvent.change(textarea, { target: { value: 'check #html' } });
    const row = await screen.findByRole('option');
    expect(row.getAttribute('data-cmd')).toBe('#crates/web/src/html.rs');
    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 13 });
    await waitFor(() => expect(textarea.value).toBe('check crates/web/src/html.rs '));

    // Esc dismisses command popover
    fireEvent.change(textarea, { target: { value: '/' } });
    expect(await screen.findByRole('listbox', { name: '命令补全' })).toBeTruthy();
    fireEvent.keyDown(textarea, { key: 'ArrowDown' });
    fireEvent.keyDown(textarea, { key: 'Escape' });
    expect(screen.queryByRole('listbox', { name: '命令补全' })).toBeNull();

    // Submit a prompt then recall with ArrowUp
    fireEvent.change(textarea, { target: { value: 'remember this prompt' } });
    fireEvent.click(container.querySelector('.oc-chat-send-btn'));
    await waitFor(() => expect(textarea.value).toBe(''));
    textarea.setSelectionRange(0, 0);
    fireEvent.keyDown(textarea, { key: 'ArrowUp' });
    await waitFor(() => expect(textarea.value).toBe('remember this prompt'));
  });

  it('handles double-Esc interrupt, busy Ctrl+T refusal, and busy steer-send button inside submit capsule', async () => {
    mockNarrow(false);
    const onNotice = vi.fn();
    openStream.mockImplementation(() => ({ abort: vi.fn() }));
    const { container } = render(<ChatPanel onNotice={onNotice} />);
    const textarea = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(textarea.disabled).toBe(false));

    fireEvent.change(textarea, { target: { value: 'long task' } });
    fireEvent.click(container.querySelector('.oc-chat-send-btn'));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', expect.objectContaining({ prompt: 'long task' })));

    // Ctrl+T while busy refuses with MODE_BUSY_FLASH
    fireEvent.keyDown(textarea, { key: 't', ctrlKey: true });
    expect(onNotice).toHaveBeenCalledWith(expect.objectContaining({ text: MODE_BUSY_FLASH }));

    // Typing while busy shows both Stop and Steer-Send buttons inside submit capsule
    fireEvent.change(textarea, { target: { value: 'steer while running' } });
    expect(screen.getByRole('button', { name: '中断执行' })).toBeTruthy();
    const steerBtn = screen.getByRole('button', { name: '追加发送' });
    fireEvent.click(steerBtn);
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/operator-new/prompt', expect.objectContaining({
      prompt: 'steer while running',
      delivery: 'steer',
    })));

    // First Esc shows transient hint, second Esc within 600ms calls /interrupt
    fireEvent.keyDown(textarea, { key: 'Escape' });
    expect(await screen.findByText('再按一次 Esc 立即中断')).toBeTruthy();
    fireEvent.keyDown(textarea, { key: 'Escape' });
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/operator-new/interrupt'));
  });
});

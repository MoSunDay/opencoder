// @vitest-environment jsdom
import '../test/setup-dom.js';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { ConversationInput, DEFAULT_DESKTOP_PLACEHOLDER, DEFAULT_MOBILE_PLACEHOLDER } from './conversationInput.jsx';
import { computeMobileMaxRows, draftStorageKey } from './useDraftStorage.js';
import { COARSE_POINTER_QUERY, NARROW_SCREEN_QUERY } from '../ui/useMediaQuery.js';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPatch: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

function mockQueries({ narrow = false, coarse = false } = {}) {
  return vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({
    matches: (narrow && query === NARROW_SCREEN_QUERY) || (coarse && query === COARSE_POINTER_QUERY),
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  }));
}

const nodes = [{ id: 'n1', name: 'n1', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } }];
const dialogs = [{ session_id: 's1', title: '历史会话', first_created_at: 1, last_created_at: 2 }];

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  setState({ nodes: [], identity: { name: 'editor', role: 'editor' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs };
    if (path === '/api/sessions/s1') return { draining: false, meta: { agent: 'act' }, messages: [] };
    if (path.endsWith('/seq')) return { seq: 1 };
    if (path === '/api/agents') return { agents: [] };
    if (path.startsWith('/api/skills')) return { skills: [] };
    if (path.startsWith('/api/workspace/files')) return { files: [] };
    return {};
  });
  apiPost.mockResolvedValue({ ok: true, id: 'operator-1' });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('ConversationInput mobile vs desktop Enter contract', () => {
  it('mobile (narrow or coarse pointer): Enter does not submit, switches placeholder, and prevents double-tap submit', async () => {
    mockQueries({ narrow: true, coarse: true });
    let resolveSubmit;
    const onSubmit = vi.fn(() => new Promise((r) => { resolveSubmit = r; }));
    const { container } = render(
      <ConversationInput
        value="第一行需求"
        onChange={vi.fn()}
        onSubmit={onSubmit}
        placeholder={DEFAULT_DESKTOP_PLACEHOLDER}
        viewportHeight={460}
      />,
    );

    const textarea = container.querySelector('textarea.ant-sender-input');
    expect(container.querySelector('.oc-composer-mobile')).toBeTruthy();
    expect(textarea.getAttribute('placeholder')).toBe(DEFAULT_MOBILE_PLACEHOLDER);

    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 13 });
    expect(onSubmit).not.toHaveBeenCalled();

    const sendBtn = container.querySelector('.oc-chat-send-btn');
    fireEvent.click(sendBtn);
    fireEvent.click(sendBtn);
    expect(onSubmit).toHaveBeenCalledTimes(1);

    resolveSubmit();
    await Promise.resolve();
    expect(computeMobileMaxRows(460)).toBe(7);
    expect(computeMobileMaxRows(260)).toBe(3);
  });

  it('desktop (wide & fine pointer): Enter submits and Shift+Enter inserts newline without submitting', () => {
    mockQueries({ narrow: false, coarse: false });
    const onSubmit = vi.fn();
    const { container } = render(
      <ConversationInput
        value="桌面需求"
        onChange={vi.fn()}
        onSubmit={onSubmit}
        placeholder={DEFAULT_DESKTOP_PLACEHOLDER}
      />,
    );

    const textarea = container.querySelector('textarea.ant-sender-input');
    expect(container.querySelector('.oc-composer-mobile')).toBeNull();
    expect(textarea.getAttribute('placeholder')).toBe(DEFAULT_DESKTOP_PLACEHOLDER);

    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 13, shiftKey: true });
    expect(onSubmit).not.toHaveBeenCalled();

    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 13 });
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
});

describe('ChatPanel local draft persistence & recovery', () => {
  it('persists drafts per (node, mode, dialog), restores across remount, and clears after successful submit', async () => {
    mockQueries({ narrow: false, coarse: false });
    const newKey = draftStorageKey('n1', 'operator', null);
    const s1Key = draftStorageKey('n1', 'operator', 's1');

    const first = render(<ChatPanel />);
    const input1 = first.container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input1.disabled).toBe(false));

    // Type draft on new dialog, flush on unmount (simulating background/reload).
    fireEvent.change(input1, { target: { value: '未发送的新需求草稿' } });
    first.unmount();
    expect(localStorage.getItem(newKey)).toBe('未发送的新需求草稿');

    // Remount: draft is automatically restored.
    const second = render(<ChatPanel />);
    const input2 = second.container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input2.value).toBe('未发送的新需求草稿'));

    // Switch to historical dialog s1: gets its own isolated draft slot.
    fireEvent.click(await screen.findByText('历史会话'));
    await waitFor(() => expect(input2.value).toBe(''));
    fireEvent.change(input2, { target: { value: '历史会话补充草稿' } });
    fireEvent.click(screen.getByRole('button', { name: '回到新任务' }));
    await waitFor(() => expect(input2.value).toBe('未发送的新需求草稿'));
    expect(localStorage.getItem(s1Key)).toBe('历史会话补充草稿');

    // Submit clears persisted draft from localStorage.
    fireEvent.click(second.container.querySelector('.oc-chat-send-btn'));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', expect.objectContaining({
      node_id: 'n1',
      prompt: '未发送的新需求草稿',
    })));
    await waitFor(() => expect(localStorage.getItem(newKey)).toBeNull());
  });
});

describe('ConversationInput mobile busy queue vs steer controls', () => {
  it('offers stop, queue, and steer buttons on mobile when busy with draft', async () => {
    mockQueries({ narrow: true, coarse: true });
    const onSubmit = vi.fn();
    const onCancel = vi.fn();
    render(
      <ConversationInput
        value="下一步执行测试"
        loading
        onChange={vi.fn()}
        onSubmit={onSubmit}
        onCancel={onCancel}
      />,
    );

    const queueBtn = screen.getByRole('button', { name: '排队发送' });
    const steerBtn = screen.getByRole('button', { name: '追加发送' });
    const stopBtn = screen.getByRole('button', { name: '中断执行' });

    fireEvent.click(queueBtn);
    expect(onSubmit).toHaveBeenCalledWith('下一步执行测试', 'queue');

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    fireEvent.click(steerBtn);
    expect(onSubmit).toHaveBeenCalledWith('下一步执行测试', 'steer');

    fireEvent.click(stopBtn);
    expect(onCancel).toHaveBeenCalledTimes(1);
  });
});

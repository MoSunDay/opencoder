// @vitest-environment jsdom
// Operator-only /agent#chat contract + top-left node picker + fullscreen focus toggle:
//   - Always uses Operator creation lane (newId('operator'), no body.kind='agent'),
//     even if legacy oc_chat_mode='agent' or ?mode=agent is present;
//   - Never renders Operator/Agent mode Segmented or right-side config toolbar buttons;
//   - Node picker lives in the top-left of .oc-chat-toolbar (former mode switcher slot)
//     and filters operator-capable nodes;
//   - Fullscreen focus button toggles .oc-chat-layout--fullscreen, hides .oc-chat-sidebar,
//     and syncs fullscreen=1 cleanly in the URL.
import '../test/setup-dom.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { CHAT_MODE_STORAGE_KEY, ChatPanel } from '../chat.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { openStream } from '../sse.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPatch: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

const nodes = [
  { id: 'n1', name: 'op-node', online: true, kinds: ['operator'], snapshot: { ready: true } },
  { id: 'n2', name: 'agent-only', online: true, kinds: ['agent'], snapshot: { ready: true } },
];

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  window.history.replaceState(null, '', '/agent#chat');
  setState({ nodes: [], identity: { name: 'admin', role: 'admin' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.includes('/dialogs')) return { dialogs: [] };
    if (path.startsWith('/api/skills')) return { skills: [] };
    if (path.startsWith('/api/agents')) return { agents: [{ name: 'writer', description: 'Writer', primary: true }] };
    if (path.startsWith('/api/workspace/files')) return { files: [] };
    if (path.endsWith('/seq')) return { seq: 0 };
    if (path.includes('/inputs')) return { inputs: [] };
    return {};
  });
  apiPost.mockImplementation(async (path) => (path === '/api/sessions' ? { id: 'operator-1' } : { ok: true }));
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('Operator-only chat header & fullscreen focus contract', () => {
  it('always runs operator lane even with legacy oc_chat_mode=agent stored and omits mode/config toolbar clutter', async () => {
    localStorage.setItem(CHAT_MODE_STORAGE_KEY, JSON.stringify('agent'));
    const { container } = render(<ChatPanel />);

    // Auto-selects the sole operator-executable node (op-node), ignoring agent-only node.
    const textarea = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(textarea.disabled).toBe(false));
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/nodes/n1/dialogs?kind=operator'));

    // No Operator/Agent mode Segmented and no right-side config buttons.
    expect(container.querySelector('.ant-segmented[aria-label="会话模式"]')).toBeNull();
    expect(screen.queryByText('Agent 模式')).toBeNull();
    expect(screen.queryByText('Operator 模式')).toBeNull();
    expect(screen.queryByRole('button', { name: '启动配置' })).toBeNull();
    expect(screen.queryByRole('button', { name: /模s*型/ })).toBeNull();
    expect(screen.queryByRole('button', { name: '转 TODO' })).toBeNull();

    // Operator selector & fullscreen live inside .oc-chat-sidebar; zero .oc-chat-toolbar in .oc-chat-main.
    expect(container.querySelector('.oc-chat-sidebar .oc-chat-sidebar-operator [aria-label="选择 Operator"]')).toBeTruthy();
    expect(container.querySelector('.oc-chat-main .oc-chat-toolbar')).toBeNull();

    // Submitting always creates an operator-kind session (no kind='agent').
    fireEvent.change(textarea, { target: { value: 'hello operator' } });
    fireEvent.click(container.querySelector('.oc-chat-send-btn'));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', {
      id: expect.stringMatching(/^operator-/),
      node_id: 'n1',
      agent: 'act',
      prompt: 'hello operator',
    }));
  });

  it('keeps the task sidebar in fullscreen mode and supports collapsing/expanding it cleanly', async () => {
    const { container } = render(<ChatPanel />);
    await waitFor(() => expect(container.querySelector('.oc-chat-sidebar')).toBeTruthy());

    // Enter fullscreen: task sidebar stays visible, URL syncs fullscreen=1.
    fireEvent.click(screen.getByRole('button', { name: '全屏显示' }));
    await waitFor(() => expect(container.querySelector('.oc-chat-layout--fullscreen')).toBeTruthy());
    expect(container.querySelector('.oc-chat-sidebar')).toBeTruthy();
    expect(window.location.hash).toContain('fullscreen=1');

    // Collapse task sidebar via header button -> hidden, floating expand rail appears with no top bar.
    fireEvent.click(screen.getByRole('button', { name: '收起任务栏' }));
    await waitFor(() => expect(container.querySelector('.oc-chat-sidebar')).toBeNull());
    expect(container.querySelector('.oc-chat-layout--sidebar-collapsed')).toBeTruthy();
    expect(container.querySelector('.oc-chat-main .oc-chat-toolbar')).toBeNull();
    expect(container.querySelector('.oc-chat-floating-rail [aria-label="展开任务栏"]')).toBeTruthy();

    // Expand task sidebar back open.
    fireEvent.click(screen.getByRole('button', { name: '展开任务栏' }));
    await waitFor(() => expect(container.querySelector('.oc-chat-sidebar')).toBeTruthy());
    expect(container.querySelector('.oc-chat-layout--sidebar-collapsed')).toBeNull();

    // Exit fullscreen removes fullscreen=1 from URL.
    fireEvent.click(screen.getByRole('button', { name: '退出全屏' }));
    await waitFor(() => expect(container.querySelector('.oc-chat-layout--fullscreen')).toBeNull());
    expect(window.location.hash).not.toContain('fullscreen=1');
  });

  it('starts in fullscreen focus mode with task sidebar kept when opened with /agent#chat?fullscreen=1', async () => {
    window.history.replaceState(null, '', '/agent#chat?node=op-node&fullscreen=1');
    const { container } = render(<ChatPanel />);
    await waitFor(() => expect(container.querySelector('.oc-chat-layout--fullscreen')).toBeTruthy());
    expect(container.querySelector('.oc-chat-sidebar')).toBeTruthy();
    expect(screen.getByRole('button', { name: '收起任务栏' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '退出全屏' })).toBeTruthy();
  });
});

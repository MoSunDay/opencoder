// @vitest-environment jsdom
// Narrow-screen chat IA (chat/chatMobileNav.jsx + chatToolbar.jsx on
// ui/useMediaQuery.js; the viewport is the fake window.matchMedia):
//   ≤767px  the inline session list is gone and a「会话 N」trigger opens a
//            left Drawer holding the same node picker + list; picking a
//            session closes the drawer and still opens the session; the
//            Agent-mode run-mode Tag + description collapse into one tooltip
//            button;
//   ≥768px  the inline sidebar renders exactly as before — no trigger, no
//            drawer, Tag + description visible — and a live width change
//            swaps between the two shells.
import '../test/setup-dom.js';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { ChatSidebar } from './chatMobileNav.jsx';
import { ClearConfirmBar } from './ClearConfirmBar.jsx';
import { SubagentViewModal } from '../subagentView.jsx';
import { RUN_MODE_TEXT } from './chatToolbar.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { openStream } from '../sse.js';
import { NARROW_SCREEN_QUERY } from '../ui/useMediaQuery.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

const nodes = [{ id: 'n1', name: 'n1', online: true, kinds: ['agent', 'operator'], snapshot: { ready: true } }];
const dialogs = [{ session_id: 's1', title: '已有会话', first_created_at: 1, last_created_at: 2 }];
const snapshot = { meta: { agent: 'act' }, messages: [] };
const agents = [{ name: 'writer', description: 'Writer soul: small diffs.', primary: true }];

/// Fake matchMedia whose narrow query can flip while mounted (the real hook
/// re-renders on the `change` event — see ui/useMediaQuery.test.js).
function installMatchMedia(narrow) {
  const state = { listeners: new Set(), narrow };
  vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({
    media: String(query),
    get matches() { return query === NARROW_SCREEN_QUERY && state.narrow; },
    addEventListener: (type, fn) => { if (type === 'change') state.listeners.add(fn); },
    removeEventListener: (type, fn) => { if (type === 'change') state.listeners.delete(fn); },
  }));
  state.setNarrow = (value) => act(() => {
    state.narrow = value;
    for (const fn of state.listeners) fn({ matches: value });
  });
  return state;
}

const trigger = () => screen.getByRole('button', { name: /^会话 \d+$/ });
const inlineSidebar = () => document.querySelector('.oc-chat-layout > .oc-chat-sidebar');
const pickNodeIn = async (scope) => {
  fireEvent.mouseDown(within(scope).getByLabelText('选择 Operator').closest('.ant-select'));
  const el = await waitFor(() => {
    const hit = document.querySelector('.oc-op-option[data-node-id="n1"]');
    if (!hit) throw new Error('wait n1 operator');
    return hit.closest('.ant-select-item-option');
  });
  fireEvent.click(el);
};

let media;
beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear(); // 模式 Segmented 持久化在 oc_chat_mode，不能跨用例串味
  media = installMatchMedia(true);
  setState({ nodes: [] });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs };
    if (path === '/api/sessions/s1') return snapshot;
    if (path === '/api/agents') return { agents };
    if (path.endsWith('/seq')) return { seq: 0 };
    return {};
  });
  apiPost.mockImplementation(async (path) => (path === '/api/sessions' ? { id: 'created' } : { ok: true }));
});
afterEach(() => { vi.restoreAllMocks(); });

describe('narrow-screen chat sidebar shell', () => {
  it('mobile: renders the 会话 trigger and no inline sidebar', () => {
    const { container } = render(<ChatPanel />);
    expect(trigger().textContent).toBe('会话 0');
    expect(trigger().className).toContain('oc-chat-sidebar-trigger');
    expect(inlineSidebar()).toBeNull();
    expect(container.querySelector('.oc-chat-sidebar-mobile')).toBeTruthy();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('mobile: the trigger opens a left drawer with the session list while node picker lives in quick settings', async () => {
    render(<ChatPanel />);
    await waitFor(() => expect(trigger().textContent).toBe('会话 1'));
    fireEvent.click(trigger());
    const drawer = await screen.findByRole('dialog');
    expect(drawer.closest('.ant-drawer-left')).toBeTruthy();
    expect(drawer.closest('.ant-drawer').className).toContain('oc-chat-drawer');
    expect(within(drawer).queryByLabelText('选择 Operator')).toBeNull();
    expect(within(drawer).getByRole('button', { name: /删除全部会话/ })).toBeTruthy();
    await within(drawer).findByText('已有会话');
    expect(apiGet).toHaveBeenCalledWith('/api/nodes/n1/dialogs?kind=operator');
    expect(inlineSidebar()).toBeNull();
  });

  it('mobile: selecting a session closes the drawer and opens that session', async () => {
    const { container } = render(<ChatPanel />);
    await waitFor(() => expect(trigger().textContent).toBe('会话 1'));
    fireEvent.click(trigger());
    const drawer = await screen.findByRole('dialog');
    fireEvent.click(await within(drawer).findByText('已有会话'));
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/sessions/s1'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(inlineSidebar()).toBeNull();
    expect(container.querySelector('textarea.ant-sender-input').disabled).toBe(false);
  });

  it('mobile: the drawer selection callback fires with the session id', async () => {
    const onActiveChange = vi.fn();
    render(
      <ChatSidebar nodes={nodes} nodeSel="n1" dialogs={dialogs} activeKey={null} onActiveChange={onActiveChange} />,
    );
    fireEvent.click(trigger());
    const drawer = await screen.findByRole('dialog');
    fireEvent.click(await within(drawer).findByText('已有会话'));
    expect(onActiveChange).toHaveBeenCalledWith('s1');
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('mobile: closing the drawer keeps the chat mounted', async () => {
    render(<ChatPanel />);
    fireEvent.click(trigger());
    const drawer = await screen.findByRole('dialog');
    fireEvent.click(within(drawer).getByRole('button', { name: 'Close' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(trigger()).toBeTruthy();
    expect(document.querySelector('textarea.ant-sender-input')).toBeTruthy();
  });

  it('desktop: renders the inline sidebar as before — no trigger, no drawer', async () => {
    media = installMatchMedia(false);
    render(<ChatPanel />);
    const sidebar = inlineSidebar();
    expect(sidebar).toBeTruthy();
    expect(sidebar.className).toContain('oc-chat-sidebar');
    expect(sidebar.className).not.toContain('oc-chat-sidebar--embedded');
    expect(screen.queryByRole('button', { name: /^会话 \d+$/ })).toBeNull();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.querySelector('.oc-chat-sidebar-mobile')).toBeNull();
    expect(screen.getByLabelText('选择 Operator')).toBeTruthy();
    expect(screen.getByRole('button', { name: '全屏显示' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: /模s*型/ })).toBeNull();
    await pickNodeIn(document.body);
    expect(await screen.findByText('已有会话')).toBeTruthy();
  });

  it('a live width change swaps the shells and closes an open drawer', async () => {
    render(<ChatPanel />);
    expect(trigger()).toBeTruthy();
    fireEvent.click(trigger());
    await screen.findByRole('dialog');
    media.setNarrow(false);
    await waitFor(() => expect(inlineSidebar()).toBeTruthy());
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(screen.queryByRole('button', { name: /^会话 \d+$/ })).toBeNull();
    media.setNarrow(true);
    await waitFor(() => expect(inlineSidebar()).toBeNull());
    expect(trigger().textContent).toBe('会话 1');
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});

describe('narrow-screen chat toolbar & fullscreen focus', () => {
  const openQuickSettings = async () => {
    fireEvent.click(screen.getByRole('button', { name: '会话快捷设置' }));
    return screen.findByRole('dialog');
  };

  it('mobile: collapses node selector, act/plan and status bar into top bar pill + bottom quick settings sheet without mode/config clutter', async () => {
    const { container } = render(<ChatPanel />);
    await waitFor(() => expect(screen.getByRole('button', { name: '会话快捷设置' }).textContent).toContain('n1 / root · act'));
    expect(container.querySelector('.oc-chat-toolbar')).toBeNull();
    expect(container.querySelector('.oc-chat-status-bar')).toBeNull();

    const sheet = await openQuickSettings();
    expect(sheet.closest('.ant-drawer-bottom')).toBeTruthy();
    expect(within(sheet).getByLabelText('选择 Operator')).toBeTruthy();
    expect(sheet.querySelector('.ant-segmented[aria-label="agent 切换"]')).toBeNull();
    expect(sheet.querySelector('.oc-chat-status-bar')).toBeTruthy();
    expect(sheet.querySelector('.ant-segmented[aria-label="会话模式"]')).toBeNull();
    expect(within(sheet).queryByRole('button', { name: '启动配置' })).toBeNull();
    expect(within(sheet).queryByRole('button', { name: /模s*型/ })).toBeNull();

    // Growing back to desktop closes the quick settings sheet and restores inline header.
    media.setNarrow(false);
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    await waitFor(() => expect(container.querySelector('.oc-chat-sidebar [aria-label="选择 Operator"]')).toBeTruthy());
    expect(container.querySelector('.oc-chat-main .oc-chat-toolbar')).toBeNull();
  });

  it('mobile: fullscreen focus keeps the 会话 task drawer trigger while syncing fullscreen=1 in URL', async () => {
    const { container } = render(<ChatPanel />);
    await waitFor(() => expect(trigger().textContent).toBe('会话 1'));

    fireEvent.click(screen.getByRole('button', { name: '全屏显示' }));
    await waitFor(() => expect(container.querySelector('.oc-chat-mobile-topbar--fullscreen')).toBeTruthy());
    expect(trigger().textContent).toBe('会话 1');
    expect(screen.getByRole('button', { name: '会话快捷设置' })).toBeTruthy();
    expect(window.location.hash).toContain('fullscreen=1');

    fireEvent.click(screen.getByRole('button', { name: '退出全屏' }));
    await waitFor(() => expect(container.querySelector('.oc-chat-mobile-topbar--fullscreen')).toBeNull());
    expect(window.location.hash).not.toContain('fullscreen=1');
  });

  it('mobile: auto-selects the sole online node for 1-step input and submit without opening the drawer', async () => {
    const { container } = render(<ChatPanel />);
    const input = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input.disabled).toBe(false));
    expect(screen.queryByRole('dialog')).toBeNull();
    fireEvent.change(input, { target: { value: '手机直接提需求' } });
    // Mobile Enter inserts newline and must NOT accidentally trigger submit.
    fireEvent.keyDown(input, { key: 'Enter', keyCode: 13 });
    expect(apiPost).not.toHaveBeenCalled();
    fireEvent.click(container.querySelector('.oc-chat-send-btn'));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', {
      id: expect.stringMatching(/^operator-/), node_id: 'n1', agent: 'act', prompt: '手机直接提需求',
    }));
  });

  it('mobile: omits explicit 新建对话 button in top bar and resets an active session via drawer 回到新任务', async () => {
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs };
      if (path === '/api/sessions/s1') {
        return { meta: { agent: 'act' }, messages: [{ role: 'user', blocks: [{ kind: 'text', text: '旧手机消息' }] }] };
      }
      if (path === '/api/agents') return { agents };
      if (path.endsWith('/seq')) return { seq: 0 };
      return {};
    });
    render(<ChatPanel />);
    await waitFor(() => expect(trigger().textContent).toBe('会话 1'));
    expect(screen.queryByRole('button', { name: /新建对话/ })).toBeNull();
    fireEvent.click(trigger());
    const drawer = await screen.findByRole('dialog');
    expect(within(drawer).queryByRole('button', { name: /新建对话/ })).toBeNull();
    fireEvent.click(await within(drawer).findByText('已有会话'));
    expect(await screen.findByText('旧手机消息')).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

    fireEvent.click(trigger());
    const reopenDrawer = await screen.findByRole('dialog');
    fireEvent.click(within(reopenDrawer).getByRole('button', { name: '回到新任务' }));
    expect(screen.queryByText('旧手机消息')).toBeNull();
    expect(screen.getByText('输入任务即可开始对话')).toBeTruthy();
  });

  it('mobile: offline node alert opens the node drawer while preserving the unsent draft', async () => {
    let currentNodes = nodes;
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes: currentNodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs };
      if (path === '/api/agents') return { agents };
      return {};
    });
    const { container } = render(<ChatPanel />);
    const input = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input.disabled).toBe(false));
    fireEvent.change(input, { target: { value: '草稿不能丢' } });

    currentNodes = [{ ...nodes[0], online: false }];
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });

    const switchBtn = await screen.findByRole('button', { name: '切换节点' });
    expect(input.value).toBe('草稿不能丢');
    fireEvent.click(switchBtn);
    expect(await screen.findByRole('dialog')).toBeTruthy();
    expect(input.value).toBe('草稿不能丢');
  });

  it('mobile: switching sessions in the drawer while running detaches SSE without interrupting remote execution and resumes on return', async () => {
    openStream.mockReturnValue({ abort: vi.fn() });
    const twoDialogs = [
      { session_id: 's1', title: '手机运行中会话', first_created_at: 1, last_created_at: 2 },
      { session_id: 's2', title: '手机空闲会话', first_created_at: 3, last_created_at: 4 },
    ];
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: twoDialogs };
      if (path === '/api/sessions/s1') {
        return { draining: true, meta: { agent: 'act' }, messages: [{ role: 'user', blocks: [{ kind: 'text', text: 's1 执行中' }] }] };
      }
      if (path === '/api/sessions/s2') {
        return { draining: false, meta: { agent: 'act' }, messages: [{ role: 'user', blocks: [{ kind: 'text', text: 's2 历史内容' }] }] };
      }
      if (path === '/api/sessions/s1/seq') return { seq: 15 };
      if (path === '/api/sessions/s2/seq') return { seq: 2 };
      if (path === '/api/agents') return { agents };
      if (path.includes('/inputs')) return { inputs: [] };
      if (path.endsWith('/subagents')) return { tasks: [] };
      if (path.endsWith('/questions')) return { questions: [] };
      return {};
    });

    render(<ChatPanel />);
    await waitFor(() => expect(trigger().textContent).toBe('会话 2'));
    fireEvent.click(trigger());
    const d1 = await screen.findByRole('dialog');
    fireEvent.click(await within(d1).findByText('手机运行中会话'));
    await waitFor(() => expect(openStream).toHaveBeenCalledTimes(1));

    // Reopen drawer while running and switch to s2.
    fireEvent.click(trigger());
    const d2 = await screen.findByRole('dialog');
    fireEvent.click(await within(d2).findByText('手机空闲会话'));
    expect(await screen.findByText('s2 历史内容')).toBeTruthy();
    expect(openStream.mock.calls[0][0].signal.aborted).toBe(true);
    expect(apiPost.mock.calls.some(([path]) => path.includes('/interrupt'))).toBe(false);

    // Reopen drawer: s1 carries the running badge and clicking it resumes SSE.
    fireEvent.click(trigger());
    const d3 = await screen.findByRole('dialog');
    expect(within(d3).getByText('运行中')).toBeTruthy();
    fireEvent.click(within(d3).getByText('手机运行中会话'));
    await waitFor(() => expect(openStream).toHaveBeenCalledTimes(2));
    expect(openStream.mock.calls[1][0]).toMatchObject({ sessionId: 's1', after: 15 });
  });

  it('mobile: SubagentViewModal opens as fullscreen Drawer and ClearConfirmBar carries mobile wrapping class', async () => {

    const subView = render(
      <SubagentViewModal
        open
        sessionId="s1"
        turn={{ id: 't1', agent: 'explore', status: 'running', events: [{ kind: 'text', role: 'assistant', text: '子代理输出' }] }}
        onClose={vi.fn()}
      />,
    );
    expect(document.querySelector('.oc-chat-fullscreen-sheet.ant-drawer')).toBeTruthy();
    expect(subView.getByText('← back')).toBeTruthy();

    const clearView = render(<ClearConfirmBar remaining={4} onConfirm={vi.fn()} onCancel={vi.fn()} />);
    expect(clearView.container.querySelector('.oc-clear-confirm-bar')).toBeTruthy();
  });
});

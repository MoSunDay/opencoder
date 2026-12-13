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
  fireEvent.mouseDown(within(scope).getByLabelText('执行节点').closest('.ant-select'));
  fireEvent.click(await screen.findByText('n1', { selector: '.ant-select-item-option-content' }));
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

  it('mobile: the trigger opens a left drawer with the node picker and session list', async () => {
    render(<ChatPanel />);
    fireEvent.click(trigger());
    const drawer = await screen.findByRole('dialog');
    expect(drawer.closest('.ant-drawer-left')).toBeTruthy();
    expect(drawer.closest('.ant-drawer').className).toContain('oc-chat-drawer');
    expect(within(drawer).getByLabelText('执行节点')).toBeTruthy();
    expect(within(drawer).getByRole('button', { name: /删除全部会话/ })).toBeTruthy();
    await pickNodeIn(drawer);
    await within(drawer).findByText('已有会话');
    expect(apiGet).toHaveBeenCalledWith('/api/nodes/n1/dialogs?kind=operator');
    expect(trigger().textContent).toBe('会话 1');
    expect(inlineSidebar()).toBeNull();
  });

  it('mobile: selecting a session closes the drawer and opens that session', async () => {
    const { container } = render(<ChatPanel />);
    fireEvent.click(trigger());
    const drawer = await screen.findByRole('dialog');
    await pickNodeIn(drawer);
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
    expect(screen.getByLabelText('执行节点')).toBeTruthy();
    expect(screen.queryByRole('button', { name: '运行说明' })).toBeNull();
    await pickNodeIn(document.body);
    // antd 6 inserts a space between two CJK button chars ("模 型").
    expect(await screen.findByRole('button', { name: '模 型' })).toBeTruthy();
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

describe('narrow-screen chat toolbar', () => {
  // On a phone the node picker only lives inside the drawer: open it, pick,
  // close it, then drive the toolbar.
  const pickInDrawer = async () => {
    fireEvent.click(trigger());
    const drawer = await screen.findByRole('dialog');
    await pickNodeIn(drawer);
    fireEvent.click(within(drawer).getByRole('button', { name: 'Close' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  };
  const openQuickSettings = async () => {
    fireEvent.click(screen.getByRole('button', { name: '会话快捷设置' }));
    return screen.findByRole('dialog');
  };
  const switchToAgent = async (scope = document.body) => {
    await act(async () => {
      fireEvent.click(within(scope).getByText('Agent 模式'));
    });
    expect(await within(scope).findByLabelText('执行 Agent')).toBeTruthy();
  };

  it('desktop: Agent mode shows the run-mode Tag and the description text', async () => {
    media = installMatchMedia(false);
    render(<ChatPanel />);
    await pickNodeIn(document.body);
    await switchToAgent(document.body);
    expect((await screen.findByLabelText('selected-agent-run-mode')).textContent).toBe('远端宿主机');
    expect(screen.getByText('Writer soul: small diffs.')).toBeTruthy();
    expect(screen.queryByRole('button', { name: '运行说明' })).toBeNull();
    expect(screen.getByRole('button', { name: '模 型' })).toBeTruthy();
  });

  it('mobile: collapses toolbar and status bar into single-row top bar pill + bottom quick settings sheet', async () => {
    const { container } = render(<ChatPanel />);
    await waitFor(() => expect(screen.getByRole('button', { name: '会话快捷设置' }).textContent).toContain('n1 · act'));
    // Inline toolbar and status bar are absent on mobile to keep top chrome single-row (<=52px).
    expect(container.querySelector('.oc-chat-mobile-topbar')).toBeTruthy();
    expect(container.querySelector('.oc-chat-toolbar')).toBeNull();
    expect(container.querySelector('.oc-session-status')).toBeNull();

    const sheet = await openQuickSettings();
    expect(sheet.closest('.ant-drawer').className).toContain('oc-chat-bottom-sheet');
    await switchToAgent(sheet);
    const info = await within(sheet).findByRole('button', { name: '运行说明' });
    expect(info.className).toContain('oc-chat-toolbar-info');
    expect(within(sheet).queryByLabelText('selected-agent-run-mode')).toBeNull();
    expect(within(sheet).queryByText(RUN_MODE_TEXT)).toBeNull();
    expect(within(sheet).getByRole('button', { name: '模 型' })).toBeTruthy();
    // Touch-friendly: the tooltip opens on click, not on hover.
    fireEvent.click(info);
    const tip = await screen.findByRole('tooltip');
    expect(tip.textContent).toBe(RUN_MODE_TEXT + '\nWriter soul: small diffs.');

    // Crossing back to desktop width closes the quick settings sheet and restores inline chrome.
    media.setNarrow(false);
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    await waitFor(() => expect(container.querySelector('.oc-chat-toolbar')).toBeTruthy());
  });

  it('mobile: Operator mode keeps the act/plan switch and the launch entry inside the quick settings sheet', async () => {
    render(<ChatPanel />);
    await pickInDrawer();
    const sheet = await openQuickSettings();
    await waitFor(() => expect(sheet.querySelector('.ant-segmented[aria-label="agent 切换"]')).toBeTruthy());
    expect(within(sheet).getByRole('button', { name: '启动配置' })).toBeTruthy();
    expect(within(sheet).queryByRole('button', { name: '运行说明' })).toBeNull();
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

  it('mobile: Operator launch config opens as Bottom Sheet, SubagentViewModal as fullscreen Drawer, and ClearConfirmBar carries mobile wrapping class', async () => {
    render(<ChatPanel />);
    await waitFor(() => expect(screen.getByRole('button', { name: '会话快捷设置' }).textContent).toContain('n1 · act'));
    fireEvent.click(screen.getByRole('button', { name: '会话快捷设置' }));
    const sheet = await screen.findByRole('dialog');
    fireEvent.click(within(sheet).getByRole('button', { name: '启动配置' }));

    await waitFor(() => expect(screen.getByLabelText('Operator Harness')).toBeTruthy());
    expect(document.querySelector('.oc-chat-bottom-sheet.ant-drawer')).toBeTruthy();
    expect(document.querySelector('.ant-modal')).toBeNull();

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

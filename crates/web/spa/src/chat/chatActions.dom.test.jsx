// @vitest-environment jsdom
// Chat top bar + sidebar actions:
//   page-level 模式 Segmented (Operator/Agent) + Operator act/plan Segmented,
//   which is clickable once a node is selected — with no
//   session the choice is staged locally and rides session creation (`agent`
//   field); with an idle session it POSTs /agent. Sidebar rows expose a hover
//   删除 menu confirmed via Modal.confirm.
import '../test/setup-dom.js';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { setState } from '../store.js';
import { apiDel, apiGet, apiPost } from '../api.js';
import { openStream } from '../sse.js';
vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

const nodes = [{ id: 'n1', name: 'n1', online: true, kinds: ['agent', 'operator'], snapshot: { ready: true } }];
const dialogs = [{ session_id: 's1', title: '已有会话', first_created_at: 1, last_created_at: 2 }];
const snapshot = { meta: { agent: 'act' }, messages: [] };

const pick = async (name) => {
  fireEvent.mouseDown(screen.getByLabelText('选择 Operator').closest('.ant-select'));
  const el = await waitFor(() => {
    const hit = document.querySelector(`.oc-op-option[data-node-name="${name}"], .oc-op-option[data-node-id="${name}"]`);
    if (!hit) throw new Error('wait option ' + name);
    return hit.closest('.ant-select-item-option');
  });
  fireEvent.click(el);
};

const selectedSegment = (container, label) => container
  .querySelector(`.ant-segmented[aria-label="${label}"]`)
  ?.querySelector('.ant-segmented-item-selected')?.textContent;

const send = async (container, prompt) => {
  const input = container.querySelector('textarea.ant-sender-input');
  await waitFor(() => expect(input.disabled).toBe(false));
  fireEvent.change(input, { target: { value: prompt } });
  fireEvent.keyDown(input, { key: 'Enter', keyCode: 13 });
};

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  setState({ nodes: [] });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs };
    if (path === '/api/sessions/s1') return snapshot;
    if (path.endsWith('/seq')) return { seq: 0 };
    return {};
  });
  apiPost.mockImplementation(async (path) => path === '/api/sessions' ? { id: 'agent-created' } : { ok: true });
  apiDel.mockResolvedValue({ ok: true });
});

describe('chat top bar', () => {
  it('places node selector + act/plan on the left and fullscreen toggle on the right with no mode switch or config clutter', async () => {
    const { container } = render(<ChatPanel />);
    await pick('n1');
    await waitFor(() => expect(container.querySelector('.ant-segmented[aria-label="agent 切换"]')).toBeTruthy());
    const toolbar = container.querySelector('.oc-chat-toolbar');
    expect(toolbar.querySelector('[aria-label="选择 Operator"]')).toBeTruthy();
    expect(container.querySelector('.oc-chat-sidebar [aria-label="选择 Operator"]')).toBeNull();
    expect(container.querySelector('.ant-segmented[aria-label="会话模式"]')).toBeNull();
    expect(screen.getByRole('button', { name: '全屏显示' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: /模s*型/ })).toBeNull();
    expect(screen.queryByRole('button', { name: /子任务/ })).toBeNull();
    expect(screen.queryByRole('button', { name: /审s*阅/ })).toBeNull();
    expect(screen.queryByRole('button', { name: '转 TODO' })).toBeNull();
    expect(screen.queryByRole('button', { name: '启动配置' })).toBeNull();
  });

  it('act/plan is clickable before any session exists and stages the mode onto creation', async () => {
    const { container } = render(<ChatPanel />);
    await pick('n1');
    const seg = await waitFor(() => {
      const el = container.querySelector('.ant-segmented[aria-label="agent 切换"] .ant-segmented-item-input');
      expect(el).toBeTruthy();
      expect(el.disabled).toBe(false);
      return el;
    });
    expect(seg.disabled).toBe(false);
    expect(selectedSegment(container, 'agent 切换')).toBe('act');

    await act(async () => {
      fireEvent.click(screen.getByText('plan'));
    });
    // Staged locally: no session, so no /agent POST yet.
    expect(selectedSegment(container, 'agent 切换')).toBe('plan');
    expect(apiPost).not.toHaveBeenCalled();

    await send(container, '只读规划');
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions',
      { id: expect.stringMatching(/^operator-/), node_id: 'n1', agent: 'plan', prompt: '只读规划' }));
    expect(apiPost.mock.calls.filter(([path]) => path.endsWith('/agent'))).toHaveLength(0);
  });

  it('switches the mode of an opened session through POST /agent', async () => {
    const { container } = render(<ChatPanel />);
    await pick('n1');
    fireEvent.click(await screen.findByText('已有会话'));
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/sessions/s1'));
    expect(selectedSegment(container, 'agent 切换')).toBe('act');

    await act(async () => {
      fireEvent.click(screen.getByText('plan'));
    });
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/s1/agent', { value: 'plan' }));
    expect(selectedSegment(container, 'agent 切换')).toBe('plan');
  });
});

describe('sidebar session deletion', () => {
  it('deletes a session after the hover menu 删除 is confirmed', async () => {
    const { container } = render(<ChatPanel />);
    await pick('n1');
    fireEvent.click(await screen.findByText('已有会话'));
    await waitFor(() => expect(container.querySelector('li.ant-conversations-item-active')).toBeTruthy());

    // Hover reveals the ... trigger; the dropdown itself opens on click.
    fireEvent.click(container.querySelector('.ant-conversations-menu-icon'));
    const dropdown = await waitFor(() => {
      const el = document.querySelector('.ant-dropdown:not(.ant-dropdown-hidden)');
      expect(el).toBeTruthy();
      return el;
    });
    fireEvent.click(dropdown.querySelector('.ant-dropdown-menu-item'));

    // Confirm inside Modal.confirm
    const modal = await waitFor(() => {
      const el = document.querySelector('.ant-modal-confirm');
      expect(el).toBeTruthy();
      return el;
    });
    // Modal.confirm ok is the dangerous primary button.
    await act(async () => {
      fireEvent.click(modal.querySelector('.ant-btn-dangerous'));
    });
    await waitFor(() => expect(apiDel).toHaveBeenCalledWith('/api/sessions/s1'));
    await waitFor(() => {
      expect(container.querySelector('li.ant-conversations-item-active')).toBeNull();
      expect(screen.queryByText('已有会话')).toBeNull();
    });
  });

  it('keeps the session when the confirm dialog is cancelled', async () => {
    const { container } = render(<ChatPanel />);
    await pick('n1');
    fireEvent.click(await screen.findByText('已有会话'));
    await waitFor(() => expect(container.querySelector('li.ant-conversations-item-active')).toBeTruthy());

    fireEvent.click(container.querySelector('.ant-conversations-menu-icon'));
    const dropdown = await waitFor(() => {
      const el = document.querySelector('.ant-dropdown:not(.ant-dropdown-hidden)');
      expect(el).toBeTruthy();
      return el;
    });
    fireEvent.click(dropdown.querySelector('.ant-dropdown-menu-item'));
    const modal = await waitFor(() => {
      const el = document.querySelector('.ant-modal-confirm');
      expect(el).toBeTruthy();
      return el;
    });
    await act(async () => {
      const cancel = [...modal.querySelectorAll('.ant-modal-confirm-btns button')]
        .find((b) => !b.className.includes('ant-btn-dangerous'));
      fireEvent.click(cancel);
    });
    // antd keeps the closed dialog DOM around for its exit animation; poll
    // briefly and assert the delete was never issued.
    await act(async () => { await new Promise((r) => setTimeout(r, 120)); });
    expect(apiDel).not.toHaveBeenCalled();
    expect(await screen.findByText('已有会话')).toBeTruthy();
  });
});

describe('running switch guard and hard-cancel latch', () => {
  it('switches away from a running session without calling /interrupt, shows running badge, and resumes streaming on switch-back', async () => {
    openStream.mockReturnValue({ abort: vi.fn() });
    const twoDialogs = [
      { session_id: 's1', title: '运行任务一', first_created_at: 1, last_created_at: 2 },
      { session_id: 's2', title: '历史任务二', first_created_at: 3, last_created_at: 4 },
    ];
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: twoDialogs };
      if (path === '/api/sessions/s1') {
        return {
          draining: true,
          meta: { agent: 'act' },
          messages: [{ role: 'user', blocks: [{ kind: 'text', text: '任务一运行中' }] }],
        };
      }
      if (path === '/api/sessions/s2') {
        return {
          draining: false,
          meta: { agent: 'act' },
          messages: [{ role: 'user', blocks: [{ kind: 'text', text: '任务二历史记录' }] }],
        };
      }
      if (path === '/api/sessions/s1/seq') return { seq: 11 };
      if (path === '/api/sessions/s2/seq') return { seq: 4 };
      if (path.endsWith('/inputs') || path.includes('/inputs?')) return { inputs: [] };
      if (path.endsWith('/subagents')) return { tasks: [] };
      if (path.endsWith('/questions')) return { questions: [] };
      return {};
    });
    const onNotice = vi.fn();
    render(<ChatPanel onNotice={onNotice} />);
    fireEvent.click(await screen.findByText('运行任务一'));
    await waitFor(() => expect(openStream).toHaveBeenCalledTimes(1));

    // Switch to idle s2 while s1 is actively streaming.
    fireEvent.click(screen.getByText('历史任务二'));
    expect(await screen.findByText('任务二历史记录')).toBeTruthy();
    expect(openStream.mock.calls[0][0].signal.aborted).toBe(true);
    expect(apiPost.mock.calls.some(([path]) => path.includes('/interrupt'))).toBe(false);
    expect(onNotice).toHaveBeenCalledWith(expect.objectContaining({
      type: 'info',
      text: expect.stringContaining('远端后台运行'),
    }));
    // Background running badge remains visible on s1 in the sidebar list.
    expect(screen.getByText('运行中')).toBeTruthy();

    // Switch back to s1 → reconnects live SSE stream automatically.
    fireEvent.click(screen.getByText('运行任务一'));
    await waitFor(() => expect(openStream).toHaveBeenCalledTimes(2));
    expect(openStream.mock.calls[1][0]).toMatchObject({ sessionId: 's1', after: 11 });
  });

  it('shows hard-cancel latch banner after /interrupt with pending inputs and clears it after 立即吸收', async () => {
    openStream.mockReturnValue({ abort: vi.fn() });
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs };
      if (path === '/api/sessions/s1') {
        return {
          draining: true,
          meta: { agent: 'act' },
          messages: [{ role: 'user', blocks: [{ kind: 'text', text: '正在执行' }] }],
        };
      }
      if (path.includes('/inputs?delivery=queue')) {
        return { inputs: [{ seq: 9, delivery: 'queue', prompt: '下一条待发需求' }] };
      }
      if (path.includes('/inputs?delivery=steer')) return { inputs: [] };
      if (path.endsWith('/seq')) return { seq: 3 };
      if (path.endsWith('/subagents')) return { tasks: [] };
      if (path.endsWith('/questions')) return { questions: [] };
      return {};
    });
    apiPost.mockImplementation(async (path) => {
      if (path === '/api/sessions/s1/steer') return { ok: true, action: 'started' };
      return { ok: true };
    });

    const { container } = render(<ChatPanel />);
    fireEvent.click(await screen.findByText('已有会话'));
    await waitFor(() => expect(openStream).toHaveBeenCalledOnce());
    expect(await screen.findByText('下一条待发需求')).toBeTruthy();
    expect(screen.queryByRole('status', { name: '硬取消锁存提示' })).toBeNull();

    // Click Sender stop/cancel button → POST /interrupt → latch banner appears.
    const stopBtn = container.querySelector('button.oc-chat-send-btn');
    fireEvent.click(stopBtn);
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/s1/interrupt'));
    const banner = await screen.findByRole('status', { name: '硬取消锁存提示' });
    expect(screen.getByText('已硬取消，已暂停自动续跑')).toBeTruthy();

    // Explicit 立即吸收 clears the hard-cancel latch banner.
    fireEvent.click(within(banner).getByRole('button', { name: '立即吸收' }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/s1/steer'));
    await waitFor(() => expect(screen.queryByRole('status', { name: '硬取消锁存提示' })).toBeNull());
  });
});

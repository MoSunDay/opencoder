// @vitest-environment jsdom
import '../test/setup-dom.js';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { CHAT_NODE_STORAGE_KEY, ChatPanel } from '../chat.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));
const nodes = ['n1', 'n2'].map((id) => ({ id, name: id, online: true, kinds: ['agent', 'operator'], snapshot: { ready: true } }));
const pick = async (name) => {
  fireEvent.mouseDown(screen.getByLabelText('选择 Operator').closest('.ant-select'));
  const el = await waitFor(() => {
    const hit = document.querySelector(`.oc-op-option[data-node-name="${name}"], .oc-op-option[data-node-id="${name}"]`);
    if (!hit) throw new Error('wait option ' + name);
    return hit.closest('.ant-select-item-option');
  });
  fireEvent.click(el);
};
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
  apiGet.mockImplementation(async (path) => path === '/api/nodes' ? { nodes } : path.endsWith('/seq') ? { seq: 0 } : { dialogs: [] });
  apiPost.mockImplementation(async (path) => path === '/api/sessions' ? { id: 'operator-created' } : { ok: true });
});

describe('explicit conversation node selection', () => {
  it('does not create or send until a node is selected, then pins creation to that node', async () => {
    const { container } = render(<ChatPanel />);
    const input = container.querySelector('textarea.ant-sender-input');
    expect(input.disabled).toBe(true);
    fireEvent.change(input, { target: { value: 'do work' } });
    fireEvent.keyDown(input, { key: 'Enter', keyCode: 13 });
    expect(apiPost).not.toHaveBeenCalled();
    expect(apiGet).not.toHaveBeenCalledWith('/api/sessions?limit=50');
    await pick('n2');
    await send(container, 'do work');
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', { id: expect.stringMatching(/^operator-/), node_id: 'n2', agent: 'act', prompt: 'do work' }));
    expect(apiGet).toHaveBeenCalledWith('/api/nodes/n2/dialogs?kind=operator');
    expect(apiPost.mock.calls.some(([path]) => path.endsWith('/prompt'))).toBe(false);
  });

  it('preserves the chosen node, draft and request ID after uncertain creation', async () => {
    apiPost.mockRejectedValueOnce(new Error('connection lost'));
    const { container } = render(<ChatPanel />);
    await pick('n1'); await send(container, 'retry safely');
    await screen.findByText('error: connection lost');
    expect(container.querySelector('textarea.ant-sender-input').value).toBe('retry safely');
    await send(container, 'retry safely');
    await waitFor(() => expect(apiPost.mock.calls.filter(([path]) => path === '/api/sessions')).toHaveLength(2));
    const attempts = apiPost.mock.calls.filter(([path]) => path === '/api/sessions');
    expect(attempts[1][1]).toEqual(attempts[0][1]);
    expect(attempts[0][1].node_id).toBe('n1');
  });

  it('ignores a late conversation list from the previously selected node', async () => {
    let resolveFirst;
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return new Promise((resolve) => { resolveFirst = resolve; });
      if (path.startsWith('/api/nodes/n2/dialogs')) return { dialogs: [{ session_id: 'agent-b', title: 'node two conversation' }] };
      return {};
    });
    render(<ChatPanel />); await pick('n1'); await pick('n2');
    expect(await screen.findByText('node two conversation')).toBeTruthy();
    await act(async () => resolveFirst({ dialogs: [{ session_id: 'agent-a', title: 'late node one' }] }));
    expect(screen.queryByText('late node one')).toBeNull();
    expect(screen.getByText('node two conversation')).toBeTruthy();
  });

  it('disables offline nodes', async () => {
    apiGet.mockImplementation(async (path) => (path === '/api/nodes' ? { nodes: [{ ...nodes[0], online: false }] } : {}));
    const { container } = render(<ChatPanel />);
    fireEvent.mouseDown(screen.getByLabelText('选择 Operator').closest('.ant-select'));
    const option = await waitFor(() => {
      const hit = document.querySelector('.oc-op-option[data-node-id="n1"]');
      if (!hit) throw new Error('wait offline n1');
      return hit.closest('.ant-select-item-option');
    });
    expect(option.className).toContain('disabled');
    fireEvent.click(option);
    expect(container.querySelector('textarea.ant-sender-input').disabled).toBe(true);
    expect(apiPost).not.toHaveBeenCalled();
  });

  it('retains an existing conversation draft when the event cursor cannot be read', async () => {
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: [{ session_id: 'operator-existing', title: 'existing conversation' }] };
      if (path.endsWith('/seq')) throw new Error('cursor unavailable');
      return { dialogs: [] };
    });
    const { container } = render(<ChatPanel />);
    await pick('n1');
    fireEvent.click(await screen.findByText('existing conversation'));
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/sessions/operator-existing'));
    await send(container, 'preserve this draft');
    await screen.findByText('error: cursor unavailable');
    expect(container.querySelector('textarea.ant-sender-input').value).toBe('preserve this draft');
    expect(apiPost.mock.calls.some(([path]) => path.endsWith('/prompt'))).toBe(false);
  });

  it('ignores a late history snapshot after selecting a different node', async () => {
    let resolveSnapshot;
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: [{ session_id: 'agent-old', title: 'old conversation' }] };
      if (path === '/api/sessions/agent-old') return new Promise((resolve) => { resolveSnapshot = resolve; });
      return { dialogs: [] };
    });
    render(<ChatPanel />); await pick('n1');
    fireEvent.click(await screen.findByText('old conversation'));
    await waitFor(() => expect(resolveSnapshot).toBeTypeOf('function'));
    await pick('n2');
    await act(async () => resolveSnapshot({ messages: [{ role: 'assistant', content: 'stale history must stay hidden' }] }));
    expect(screen.queryByText('stale history must stay hidden')).toBeNull();
  });

  it('reads the model catalog from the selected conversation node', async () => {
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n2/dialogs')) return { dialogs: [{ session_id: 'agent-two', title: 'selected conversation' }] };
      if (path === '/api/models?node_id=n2') return { models: ['node-two-model'], default: 'node-two-model' };
      return {};
    });
    render(<ChatPanel />); await pick('n2');
    fireEvent.click(await screen.findByText('selected conversation'));
    fireEvent.click(await screen.findByRole('button', { name: 'node-two-model' }));
    expect(await screen.findByText('node-two-model')).toBeTruthy();
    expect(apiGet).not.toHaveBeenCalledWith('/api/models');
  });

  it('persists the chosen node in localStorage and auto-restores it on remount when online', async () => {
    const first = render(<ChatPanel />);
    await pick('n2');
    expect(localStorage.getItem(CHAT_NODE_STORAGE_KEY)).toBe('n2');
    first.unmount();

    const second = render(<ChatPanel />);
    const input = second.container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input.disabled).toBe(false));
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/nodes/n2/dialogs?kind=operator'));
    await send(second.container, 'from remembered node');
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', {
      id: expect.stringMatching(/^operator-/), node_id: 'n2', agent: 'act', prompt: 'from remembered node',
    }));
  });

  it('does not auto-restore a remembered node when it is offline', async () => {
    localStorage.setItem(CHAT_NODE_STORAGE_KEY, 'n2');
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes: [nodes[0], { ...nodes[1], online: false }] };
      return { dialogs: [] };
    });
    const { container } = render(<ChatPanel />);
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/nodes'));
    expect(container.querySelector('textarea.ant-sender-input').disabled).toBe(true);
    expect(apiGet.mock.calls.some(([path]) => path.includes('/dialogs'))).toBe(false);
  });

  it('auto-selects the sole online executable node when no remembered node exists', async () => {
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes: [nodes[0], { ...nodes[1], online: false }] };
      if (path.endsWith('/seq')) return { seq: 0 };
      return { dialogs: [] };
    });
    const { container } = render(<ChatPanel />);
    await send(container, 'sole online submit');
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', {
      id: expect.stringMatching(/^operator-/), node_id: 'n1', agent: 'act', prompt: 'sole online submit',
    }));
    // Auto-selection alone does not overwrite localStorage until the user picks explicitly.
    expect(localStorage.getItem(CHAT_NODE_STORAGE_KEY)).toBeNull();
  });

  it('keeps the unsent draft and guides node switch when the selected node goes offline', async () => {
    let currentNodes = nodes;
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes: currentNodes };
      if (path.endsWith('/seq')) return { seq: 0 };
      return { dialogs: [] };
    });
    const { container } = render(<ChatPanel />);
    await pick('n1');
    const input = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input.disabled).toBe(false));
    fireEvent.change(input, { target: { value: 'unsent important draft' } });

    currentNodes = [{ ...nodes[0], online: false }, nodes[1]];
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });

    expect(await screen.findByText('所选节点当前不可执行，请选择可用节点')).toBeTruthy();
    expect(screen.getByText(/n1.*已离线.*输入草稿已保留/)).toBeTruthy();
    expect(screen.getByRole('button', { name: '切换节点' })).toBeTruthy();
    expect(input.disabled).toBe(true);
    expect(input.value).toBe('unsent important draft');

    await pick('n2');
    await waitFor(() => expect(input.disabled).toBe(false));
    expect(input.value).toBe('unsent important draft');
  });

  it('resets an open historical dialog back to draft state via 回到新任务 while preserving node and lane', async () => {
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: [{ session_id: 's-old', title: '历史会话' }] };
      if (path === '/api/sessions/s-old') {
        return {
          meta: { agent: 'plan' },
          messages: [{ role: 'user', blocks: [{ kind: 'text', text: '旧会话消息' }] }],
        };
      }
      if (path.endsWith('/seq')) return { seq: 0 };
      return {};
    });
    const { container } = render(<ChatPanel />);
    await pick('n1');
    fireEvent.click(await screen.findByText('历史会话'));
    expect(await screen.findByText('旧会话消息')).toBeTruthy();
    await waitFor(() => expect(container.querySelector('.ant-segmented[aria-label="agent 切换"] .ant-segmented-item-selected')?.textContent).toBe('plan'));

    expect(screen.queryByRole('button', { name: /新建对话/ })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '回到新任务' }));
    expect(screen.queryByText('旧会话消息')).toBeNull();
    expect(screen.getByText('输入任务即可开始对话')).toBeTruthy();
    expect(container.querySelector('.ant-segmented[aria-label="agent 切换"] .ant-segmented-item-selected')?.textContent).toBe('act');

    await send(container, 'fresh conversation prompt');
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', {
      id: expect.stringMatching(/^operator-/), node_id: 'n1', agent: 'act', prompt: 'fresh conversation prompt',
    }));
  });
});

// @vitest-environment jsdom
import '../test/setup-dom.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { ChatPanel } from '../chat.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';

vi.mock('../api.js', async (importOriginal) => ({
  ...(await importOriginal()),
  apiGet: vi.fn(),
  apiPost: vi.fn(),
  apiDel: vi.fn(),
  apiPut: vi.fn(),
}));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

const nodes = [
  { id: 'n4', name: 'node04', online: true, kinds: ['operator'], snapshot: { ready: true } },
];

const opGroups = [
  {
    node_id: 'n4',
    node_name: 'node04',
    online: true,
    operators: [
      {
        id: 'op-root-n4', node_id: 'n4', node_name: 'node04', node_online: true,
        name: 'root', role: 'root', linux_username: 'root', uid: 0, home_dir: '/root',
        egress_mode: 'full', egress_policy: { mode: 'full' }, path_grant_count: 0, enabled: true,
      },
      {
        id: 'op-alice', node_id: 'n4', node_name: 'node04', node_online: true,
        name: 'dev-alice', role: 'isolated', linux_username: 'op-alice', uid: 1501,
        home_dir: '/home/op-alice', egress_mode: 'enforced',
        egress_policy: { mode: 'enforced', l4: { cidrs: ['10.0.0.0/24'] }, l7: [{ hosts: ['api.example.com'] }] },
        path_grant_count: 2, enabled: true,
      },
    ],
  },
];

async function pickOp(opId) {
  fireEvent.mouseDown(screen.getByLabelText('选择 Operator').closest('.ant-select'));
  const opt = await waitFor(() => {
    const hit = document.querySelector(`.oc-op-option[data-operator-id="${opId}"]`);
    if (!hit) throw new Error('wait ' + opId);
    return hit.closest('.ant-select-item-option');
  });
  fireEvent.click(opt);
}

beforeEach(() => {
  localStorage.clear();
  window.history.replaceState(null, '', '/agent#chat');
  setState({ identity: { name: 'admin', role: 'admin' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path === '/api/operators') return { groups: opGroups, operators: opGroups[0].operators };
    if (path === '/api/nodes/n4/dialogs?kind=operator&operator_id=op-root-n4') {
      return { dialogs: [{ session_id: 's-root', title: 'root 运维任务' }] };
    }
    if (path === '/api/nodes/n4/dialogs?kind=operator&operator_id=op-alice') {
      return { dialogs: [{ session_id: 's-alice', title: 'alice 隔离开发任务' }] };
    }
    if (path.includes('/skills')) return { skills: [] };
    if (path.includes('/agents')) return { agents: [] };
    if (path.includes('/files')) return { files: [] };
    return {};
  });
  apiPost.mockResolvedValue({ id: 'operator-created' });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('Operator dialog isolation, welcome identity, root warning & TUI status bar (05-2)', () => {
  it('isolates dialog lists by operator_id, sends operator_id on POST /api/sessions, and updates welcome & status bar', async () => {
    const { container } = render(<ChatPanel />);
    await pickOp('op-alice');

    // Dialog list filtered strictly by op-alice
    expect(await screen.findByText('alice 隔离开发任务')).toBeTruthy();
    expect(screen.queryByText('root 运维任务')).toBeNull();
    expect(apiGet).toHaveBeenCalledWith('/api/nodes/n4/dialogs?kind=operator&operator_id=op-alice');

    // Welcome shows node · operator (uid), home_dir, eBPF isolation summary, and NO root warning
    expect(screen.getByText(/node04 · dev-alice \(uid 1501\)/)).toBeTruthy();
    expect(screen.getByText('HOME /home/op-alice')).toBeTruthy();
    expect(screen.getByText(/eBPF 白名单（L4 1 条 · L7 1 条）/)).toBeTruthy();
    expect(screen.getByText('额外目录 2 处')).toBeTruthy();
    expect(screen.queryByText(/当前为节点 root 无限制身份/)).toBeNull();

    // Compact bottom TUI status bar shows @dev-alice (not root styled)
    const statusBar = screen.getByRole('status', { name: '会话状态栏' });
    expect(statusBar.textContent).toContain('@dev-alice');
    expect(statusBar.querySelector('.oc-tui-op-chip--root')).toBeNull();

    // Submitting a prompt binds POST /api/sessions to operator_id = op-alice
    const textarea = container.querySelector('textarea.ant-sender-input');
    fireEvent.change(textarea, { target: { value: 'hello alice' } });
    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 13 });
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions', expect.objectContaining({
      node_id: 'n4',
      operator_id: 'op-alice',
      prompt: 'hello alice',
    })));

    // Switching to root on the SAME node swaps dialog list cleanly and shows prominent root warning
    await pickOp('op-root-n4');
    expect(await screen.findByText('root 运维任务')).toBeTruthy();
    expect(screen.queryByText('alice 隔离开发任务')).toBeNull();
    expect(screen.getByText(/node04 · root \(uid 0\)/)).toBeTruthy();
    expect(screen.getByText('HOME /root')).toBeTruthy();
    expect(screen.getByRole('alert').textContent).toContain('当前为节点 root 无限制身份，所有命令直接作用于宿主机');
    expect(screen.getByRole('status', { name: '会话状态栏' }).querySelector('.oc-tui-op-chip--root').textContent).toBe('@root');
  });

  it('ignores late dialogs from a previous Operator on the same node', async () => {
    let resolveRoot;
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path === '/api/operators') return { groups: opGroups, operators: opGroups[0].operators };
      if (path.includes('operator_id=op-root-n4')) {
        return new Promise((r) => { resolveRoot = r; });
      }
      if (path.includes('operator_id=op-alice')) {
        return { dialogs: [{ session_id: 's-alice', title: 'alice 专属会话' }] };
      }
      return {};
    });

    render(<ChatPanel />);
    await pickOp('op-root-n4');
    await pickOp('op-alice');
    expect(await screen.findByText('alice 专属会话')).toBeTruthy();
    await act(async () => resolveRoot({ dialogs: [{ session_id: 's-root-late', title: '迟到的 root 会话' }] }));
    expect(screen.queryByText('迟到的 root 会话')).toBeNull();
    expect(screen.getByText('alice 专属会话')).toBeTruthy();
  });

  it('shows lightweight read-only Operator hint for viewer role', async () => {
    setState({ identity: { name: 'viewer1', role: 'viewer' } });
    render(<ChatPanel />);
    await pickOp('op-alice');
    expect(await screen.findByText(/只读模式 · 当前查看 node04 · dev-alice \(uid 1501\)/)).toBeTruthy();
    expect(screen.getByRole('status', { name: '会话状态栏' }).textContent).toContain('只读');
  });
});

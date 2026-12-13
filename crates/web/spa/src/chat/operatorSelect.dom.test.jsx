// @vitest-environment jsdom
import '../test/setup-dom.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { CHAT_OPERATOR_STORAGE_KEY, ChatPanel } from '../chat.jsx';
import { apiGet, apiPost } from '../api.js';

vi.mock('../api.js', async (importOriginal) => ({
  ...(await importOriginal()),
  apiGet: vi.fn(),
  apiPost: vi.fn(),
  apiDelete: vi.fn(),
  apiPut: vi.fn(),
}));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

const nodes = [
  { id: 'n4', name: 'node04', online: true, kinds: ['operator'], snapshot: { ready: true } },
  { id: 'n2', name: 'node02', online: false, kinds: ['operator'], snapshot: { ready: false } },
];

const operatorGroups = [
  {
    node_id: 'n4',
    node_name: 'node04',
    online: true,
    operators: [
      { id: 'op-root-n4', node_id: 'n4', node_name: 'node04', node_online: true, name: 'root', role: 'root', linux_username: 'root', uid: 0, home_dir: '/root', egress_mode: 'full', enabled: true },
      { id: 'op-alice', node_id: 'n4', node_name: 'node04', node_online: true, name: 'dev-alice', role: 'isolated', linux_username: 'op-alice', uid: 1501, home_dir: '/home/op-alice', egress_mode: 'enforced', enabled: true },
      { id: 'op-airgap', node_id: 'n4', node_name: 'node04', node_online: true, name: 'airgap', role: 'isolated', linux_username: 'op-airgap', uid: 1502, home_dir: '/home/op-airgap', egress_mode: 'deny_all', enabled: true },
    ],
  },
  {
    node_id: 'n2',
    node_name: 'node02',
    online: false,
    operators: [
      { id: 'op-root-n2', node_id: 'n2', node_name: 'node02', node_online: false, name: 'root', role: 'root', linux_username: 'root', uid: 0, home_dir: '/root', egress_mode: 'full', enabled: true },
    ],
  },
];

function stubMatchMedia(isNarrow) {
  window.matchMedia = vi.fn().mockImplementation((query) => ({
    matches: isNarrow && query.includes('767px'),
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  }));
}

beforeEach(() => {
  localStorage.clear();
  window.history.replaceState(null, '', '/agent#chat');
  stubMatchMedia(false);
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path === '/api/operators') return { groups: operatorGroups, operators: operatorGroups.flatMap((g) => g.operators) };
    if (path.includes('/dialogs')) return { dialogs: [] };
    if (path.includes('/skills')) return { skills: [] };
    if (path.includes('/agents')) return { agents: [] };
    if (path.includes('/files')) return { files: [] };
    return {};
  });
  apiPost.mockResolvedValue({ id: 'operator-new' });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('/agent#chat Operator selector (05-1)', () => {
  it('renders node-grouped OptGroups, root warning vs isolated badges, network badges, and offline disabled items', async () => {
    render(<ChatPanel />);
    const selectTrigger = await screen.findByLabelText('选择 Operator');
    fireEvent.mouseDown(selectTrigger.closest('.ant-select'));

    await waitFor(() => expect(document.querySelector('.oc-op-option[data-operator-id="op-alice"]')).toBeTruthy());

    // Node group headers (online + offline)
    expect(screen.getByText('node04', { selector: '.ant-select-item-group' })).toBeTruthy();
    expect(screen.getByText('node02（离线）', { selector: '.ant-select-item-group' })).toBeTruthy();

    // Root badge (orange-red) vs Isolated badge (green) + network egress badges
    const rootRow = document.querySelector('.oc-op-option[data-operator-id="op-root-n4"]');
    expect(within(rootRow).getByText('root · 无限制').className).toContain('oc-op-badge--root');
    expect(within(rootRow).getByText('全网')).toBeTruthy();

    const aliceRow = document.querySelector('.oc-op-option[data-operator-id="op-alice"]');
    expect(within(aliceRow).getByText('隔离用户').className).toContain('oc-op-badge--isolated');
    expect(within(aliceRow).getByText('白名单')).toBeTruthy();

    const airgapRow = document.querySelector('.oc-op-option[data-operator-id="op-airgap"]');
    expect(within(airgapRow).getByText('禁外网')).toBeTruthy();

    // Offline node operator is disabled
    const offlineOpt = document.querySelector('.oc-op-option[data-operator-id="op-root-n2"]').closest('.ant-select-item-option');
    expect(offlineOpt.className).toContain('disabled');

    // Picking dev-alice persists to localStorage and syncs URL ?operator=op-alice
    fireEvent.click(aliceRow.closest('.ant-select-item-option'));
    await waitFor(() => {
      expect(localStorage.getItem(CHAT_OPERATOR_STORAGE_KEY)).toBe('op-alice');
      expect(window.location.hash).toContain('operator=op-alice');
    });
  });

  it('auto-maps legacy ?node=node04 URL parameter to node04 default Operator and upgrades URL', async () => {
    window.history.replaceState(null, '', '/agent#chat?node=node04');
    render(<ChatPanel />);
    await waitFor(() => {
      expect(localStorage.getItem(CHAT_OPERATOR_STORAGE_KEY)).toBe('op-alice');
      expect(window.location.hash).toContain('operator=op-alice');
    });
  });

  it('restores explicit ?operator=op-root-n4 deep link and displays compact root badge in mobile top bar', async () => {
    stubMatchMedia(true);
    window.history.replaceState(null, '', '/agent#chat?operator=op-root-n4');
    render(<ChatPanel />);

    await waitFor(() => {
      expect(screen.getByText(/node04 \/ root/)).toBeTruthy();
    });
    const settingsBtn = screen.getByRole('button', { name: '会话快捷设置' });
    fireEvent.click(settingsBtn);
    const sheet = await screen.findByRole('dialog');
    expect(within(sheet).getByText('Operator 与模式设置')).toBeTruthy();
    expect(within(sheet).getByLabelText('选择 Operator')).toBeTruthy();
  });
});

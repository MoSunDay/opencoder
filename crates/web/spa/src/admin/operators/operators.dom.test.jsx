// @vitest-environment jsdom
import '../../test/setup-dom.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { OperatorsPanel } from './panel.jsx';
import { setState } from '../../store.js';
import { apiDel, apiGet, apiPatch, apiPost } from '../../api.js';

vi.mock('../../api.js', async (importOriginal) => ({
  ...(await importOriginal()),
  apiGet: vi.fn(),
  apiPost: vi.fn(),
  apiPatch: vi.fn(),
  apiDel: vi.fn(),
}));

const sampleNodes = [
  { id: 'n4', name: 'node04', online: true },
  { id: 'n2', name: 'node02', online: false },
];

const sampleOperators = [
  {
    id: 'op-root-n4', node_id: 'n4', node_name: 'node04', node_online: true,
    name: 'root', role: 'root', linux_username: 'root', uid: 0, gid: 0, home_dir: '/root',
    path_grants: [], path_grant_count: 0, egress_mode: 'full', egress_policy: { mode: 'full' },
    enabled: true, health_error: null,
  },
  {
    id: 'op-alice', node_id: 'n4', node_name: 'node04', node_online: true,
    name: 'dev-alice', role: 'isolated', linux_username: 'op-alice', uid: 1501, gid: 1501,
    home_dir: '/home/op-alice', path_grants: [{ path: '/srv/repo', mode: 'rw' }], path_grant_count: 1,
    egress_mode: 'enforced',
    egress_policy: {
      mode: 'enforced',
      l4: { cidrs: ['10.20.0.0/16'], ports: [{ start: 443, end: 443 }], proto: 'tcp', allow_dns: true, block_private_ssrf: true, block_quic: true },
      l7: [{ hosts: ['api.example.com'], methods: ['GET'], path_prefixes: ['/v1'], protocols: ['http1', 'http2'], tls_mode: 'sni_only' }],
    },
    enabled: true, health_error: null,
  },
];

beforeEach(() => {
  setState({ identity: { name: 'admin', role: 'admin' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/operators') return { operators: sampleOperators, groups: [] };
    if (path === '/api/nodes') return { nodes: sampleNodes };
    if (path === '/api/nodes/n4/operators/op-alice/status') {
      return {
        ebpf_health: {
          driver: 'ebpf-co-re-aya', btf_available: true, cgroup_v2: true,
          attached_hooks: ['cgroup/connect4', 'sockops', 'cgroup_skb/egress'],
          l7_proxy_port: 15080, active_policy_entries: 1,
        },
        audit_stats: { total: 3, allowed: 2, denied: 1, redirected: 1 },
        recent_audit_events: [
          { ts_ms: 1700000000000, layer: 'l7', proto: 'http2', dst: '93.184.216.34:443', host: 'api.example.com', method: 'GET', path: '/admin', decision: 'deny', reason: 'path_not_allowed' },
        ],
      };
    }
    return {};
  });
  apiPost.mockResolvedValue({ id: 'op-new' });
  apiPatch.mockResolvedValue({ id: 'op-alice' });
  apiDel.mockResolvedValue({ ok: true });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('Admin Operators management panel (05-3)', () => {
  it('lists built-in root (non-deletable) and custom isolated Operators, creates with ACL + eBPF L4/L7, updates, audits, and deletes with purge_home', async () => {
    const onNotice = vi.fn();
    render(<OperatorsPanel onNotice={onNotice} />);

    expect(await screen.findByText('内置不可删')).toBeTruthy();
    expect(screen.getByText('dev-alice')).toBeTruthy();
    expect(screen.getByText('/home/op-alice')).toBeTruthy();
    expect(screen.getByText('1 处 ACL')).toBeTruthy();
    expect(screen.getByText(/eBPF 白名单（L4 1 CIDR · L7 1 规则）/)).toBeTruthy();

    // Only 1 Edit and 1 Delete button exist (root row has neither!).
    expect(screen.getAllByRole('button', { name: /编辑/ })).toHaveLength(1);
    expect(screen.getAllByRole('button', { name: /删除/ })).toHaveLength(1);

    // 1. Create new Operator with extra rw path grant
    fireEvent.click(screen.getByRole('button', { name: /新建 Operator/ }));
    const drawer = await screen.findByRole('dialog');
    fireEvent.change(within(drawer).getByLabelText('Operator 名称'), { target: { value: 'dev-bob' } });
    fireEvent.click(within(drawer).getByRole('button', { name: /添加目录授权/ }));
    fireEvent.change(within(drawer).getByLabelText('授权目录 1'), { target: { value: '/srv/data' } });
    fireEvent.click(within(drawer).getByRole('button', { name: /创建并配置 Linux 隔离/ }));

    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/nodes/n4/operators', {
      name: 'dev-bob',
      path_grants: [{ path: '/srv/data', mode: 'ro' }],
      egress_policy: { mode: 'deny_all' },
    }));

    // 2. Edit existing Operator & hot-update eBPF L4/L7 policy
    fireEvent.click(screen.getByRole('button', { name: /编辑/ }));
    const editDrawer = await screen.findByRole('dialog');
    fireEvent.change(within(editDrawer).getByLabelText('L4 允许端口'), { target: { value: '443, 8000-8080' } });
    fireEvent.click(within(editDrawer).getByRole('button', { name: /保存并热更新策略/ }));
    await waitFor(() => expect(apiPatch).toHaveBeenCalledWith(
      '/api/nodes/n4/operators/op-alice',
      expect.objectContaining({
        enabled: true,
        egress_policy: expect.objectContaining({
          mode: 'enforced',
          l4: expect.objectContaining({
            ports: [{ start: 443, end: 443 }, { start: 8000, end: 8080 }],
          }),
        }),
      }),
    ));

    // 3. Open Audit drawer and inspect live eBPF health + L7 audit event
    const auditButtons = screen.getAllByRole('button', { name: /审计/ });
    fireEvent.click(auditButtons[1]);
    const auditDrawer = await screen.findByRole('dialog');
    expect(await within(auditDrawer).findByText('ebpf-co-re-aya')).toBeTruthy();
    expect(within(auditDrawer).getByText('15080')).toBeTruthy();
    expect(within(auditDrawer).getByText('path_not_allowed')).toBeTruthy();
    fireEvent.click(within(auditDrawer).getByRole('button', { name: 'Close' }));

    // 4. Delete with explicit purge_home checkbox confirmation
    fireEvent.click(screen.getByRole('button', { name: /删除/ }));
    const modal = await screen.findByRole('dialog');
    fireEvent.click(within(modal).getByRole('checkbox'));
    fireEvent.click(within(modal).getByRole('button', { name: '确认删除' }));
    await waitFor(() => expect(apiDel).toHaveBeenCalledWith('/api/nodes/n4/operators/op-alice?purge_home=true'));
  });

  it.each(['viewer', 'editor'])('disables all write buttons for non-admin role %s per RBAC', async (role) => {
    setState({ identity: { name: role, role } });
    render(<OperatorsPanel onNotice={vi.fn()} />);

    expect(await screen.findByText('dev-alice')).toBeTruthy();
    expect(screen.getByText(/当前角色为只读视图/)).toBeTruthy();
    expect(screen.getByRole('button', { name: /新建 Operator/ }).disabled).toBe(true);
    expect(screen.getByRole('button', { name: /编辑/ }).disabled).toBe(true);
    expect(screen.getByRole('button', { name: /删除/ }).disabled).toBe(true);
    // Audit viewing remains enabled
    expect(screen.getAllByRole('button', { name: /审计/ })[0].disabled).toBe(false);
  });
});

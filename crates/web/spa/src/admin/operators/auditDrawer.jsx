// admin/operators/auditDrawer.jsx — Operator 节点 eBPF 挂载健康与 L4/L7 审计事件抽屉（纯函数无 class）。
import { useCallback, useEffect, useState } from 'react';
import { Alert, Button, Descriptions, Drawer, Space, Table, Tag } from 'antd';
import { ReloadOutlined } from '@ant-design/icons';
import { apiGet } from '../../api.js';
import { MONO_VAR } from '../../ui/mono.js';

const DECISION_COLOR = {
  allow: 'green',
  deny: 'red',
  redirect: 'blue',
};

const EVENT_COLUMNS = [
  {
    title: '时间',
    dataIndex: 'ts_ms',
    width: 110,
    render: (ts) => (ts ? new Date(ts).toLocaleTimeString() : '—'),
  },
  {
    title: '层/协议',
    key: 'proto',
    width: 110,
    render: (_, ev) => (
      <span style={{ fontFamily: MONO_VAR }}>
        {(ev.layer || '').toUpperCase()} · {ev.proto || '—'}
      </span>
    ),
  },
  {
    title: '目标 / 请求',
    key: 'target',
    render: (_, ev) => (
      <div style={{ fontFamily: MONO_VAR, fontSize: 12, wordBreak: 'break-all' }}>
        <div>{ev.host || ev.dst || '—'}</div>
        {ev.method || ev.path ? (
          <div style={{ color: 'var(--oc-text-secondary, #64748b)' }}>
            {[ev.method, ev.path].filter(Boolean).join(' ')}
          </div>
        ) : null}
      </div>
    ),
  },
  {
    title: '决策',
    dataIndex: 'decision',
    width: 84,
    render: (d) => <Tag color={DECISION_COLOR[d] || 'default'}>{d || '—'}</Tag>,
  },
  {
    title: '原因',
    dataIndex: 'reason',
    width: 150,
    render: (r) => <span style={{ fontFamily: MONO_VAR, fontSize: 11 }}>{r || '—'}</span>,
  },
];

export function OperatorAuditDrawer({ open, operator = null, onClose }) {
  const [loading, setLoading] = useState(false);
  const [status, setStatus] = useState(null);
  const [error, setError] = useState('');

  const load = useCallback(async () => {
    if (!operator?.node_id || !operator?.id) return;
    setLoading(true);
    setError('');
    try {
      const res = await apiGet(
        `/api/nodes/${encodeURIComponent(operator.node_id)}/operators/${encodeURIComponent(operator.id)}/status`,
      );
      setStatus(res || null);
    } catch (e) {
      setError(e?.message || '读取节点 eBPF 状态与审计日志失败');
    } finally {
      setLoading(false);
    }
  }, [operator]);

  useEffect(() => {
    if (open) load();
  }, [open, load]);

  const ebpf = status?.ebpf_health || {};
  const stats = status?.audit_stats || {};
  const events = Array.isArray(status?.recent_audit_events) ? status.recent_audit_events : [];

  return (
    <Drawer
      open={open}
      onClose={onClose}
      size="large"
      title={operator ? `eBPF 隔离状态与审计 · ${operator.node_name || operator.node_id} / ${operator.name}` : 'eBPF 审计'}
      extra={(
        <Button size="small" icon={<ReloadOutlined aria-hidden />} loading={loading} onClick={load}>
          刷新
        </Button>
      )}
      destroyOnHidden
    >
      <Space orientation="vertical" size={14} style={{ width: '100%' }}>
        {error ? <Alert type="error" showIcon title={error} /> : null}
        {ebpf.last_error ? <Alert type="warning" showIcon title={`eBPF 诊断告警：${ebpf.last_error}`} /> : null}

        <Descriptions size="small" bordered column={2}>
          <Descriptions.Item label="驱动">{ebpf.driver || '—'}</Descriptions.Item>
          <Descriptions.Item label="内核 BTF / cgroup v2">
            {ebpf.btf_available ? 'BTF 就绪' : 'BTF 缺失'} · {ebpf.cgroup_v2 ? 'cgroup v2' : '非 cgroup v2'}
          </Descriptions.Item>
          <Descriptions.Item label="已挂载钩子数">
            {Array.isArray(ebpf.attached_hooks) ? ebpf.attached_hooks.length : 0}
          </Descriptions.Item>
          <Descriptions.Item label="L7 透明引擎端口">
            <span style={{ fontFamily: MONO_VAR }}>{ebpf.l7_proxy_port || '—'}</span>
          </Descriptions.Item>
          <Descriptions.Item label="审计统计" span={2}>
            <Space size={8}>
              <Tag>总计 {stats.total || 0}</Tag>
              <Tag color="green">放行 {stats.allowed || 0}</Tag>
              <Tag color="red">阻断 {stats.denied || 0}</Tag>
              <Tag color="blue">L7 重定向 {stats.redirected || 0}</Tag>
            </Space>
          </Descriptions.Item>
        </Descriptions>

        <Table
          size="small"
          loading={loading}
          rowKey={(r, idx) => `${r.ts_ms || 0}-${r.pid || 0}-${idx}`}
          columns={EVENT_COLUMNS}
          dataSource={events}
          pagination={{ pageSize: 10 }}
          locale={{ emptyText: '暂无 eBPF L4/L7 审计事件' }}
        />
      </Space>
    </Drawer>
  );
}

// admin/operators/panel.jsx — 管理后台节点 Operator 与 eBPF L4/L7 网络隔离管理面板（纯函数无 class）。
import { useCallback, useEffect, useMemo, useState } from 'react';
import { Alert, Button, Checkbox, Modal, Select, Space, Tag, Tooltip } from 'antd';
import { AuditOutlined, DeleteOutlined, EditOutlined, PlusOutlined } from '@ant-design/icons';
import { apiDel, apiGet, apiPatch, apiPost } from '../../api.js';
import { useStore } from '../../store.js';
import { err, ok } from '../../notice.js';
import { MONO_VAR } from '../../ui/mono.js';
import { AdminHint, AdminTable, AdminToolbar } from '../layout.jsx';
import { OperatorAuditDrawer } from './auditDrawer.jsx';
import { OperatorFormDrawer } from './operatorDrawer.jsx';
import { canManageOperators, filterOperators, summarizeEgressPolicy } from './model.js';

function notifyOperatorsChanged() {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent('opencoder:operators-changed'));
  }
}

export function OperatorsPanel({ onNotice }) {
  const { identity } = useStore();
  const canWrite = canManageOperators(identity);

  const [nodes, setNodes] = useState([]);
  const [operators, setOperators] = useState([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [nodeFilter, setNodeFilter] = useState('all');
  const [search, setSearch] = useState('');

  const [drawerState, setDrawerState] = useState({ open: false, mode: 'create', operator: null });
  const [submitting, setSubmitting] = useState(false);
  const [auditTarget, setAuditTarget] = useState(null);
  const [deleteTarget, setDeleteTarget] = useState(null);
  const [purgeHome, setPurgeHome] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [opRes, nodeRes] = await Promise.all([
        apiGet('/api/operators'),
        apiGet('/api/nodes').catch(() => ({ nodes: [] })),
      ]);
      setOperators(Array.isArray(opRes?.operators) ? opRes.operators : []);
      setNodes(Array.isArray(nodeRes?.nodes) ? nodeRes.nodes : []);
    } catch (e) {
      setError(e?.message || '读取节点 Operator 列表失败');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  const nodeOptions = useMemo(() => {
    const seen = new Map();
    for (const n of nodes) if (n?.id) seen.set(n.id, n.name || n.id);
    for (const op of operators) if (op?.node_id && !seen.has(op.node_id)) seen.set(op.node_id, op.node_name || op.node_id);
    return [{ value: 'all', label: '全部节点' }].concat(
      [...seen.entries()].map(([id, name]) => ({ value: id, label: name })),
    );
  }, [nodes, operators]);

  const rows = useMemo(
    () => filterOperators(operators, { nodeId: nodeFilter, search }),
    [operators, nodeFilter, search],
  );

  const handleDrawerSubmit = async ({ isEdit, nodeId, operatorId, payload }) => {
    setSubmitting(true);
    try {
      if (isEdit) {
        await apiPatch(
          `/api/nodes/${encodeURIComponent(nodeId)}/operators/${encodeURIComponent(operatorId)}`,
          payload,
        );
        onNotice?.(ok('Operator 权限与 eBPF 策略已热更新'));
      } else {
        await apiPost(`/api/nodes/${encodeURIComponent(nodeId)}/operators`, payload);
        onNotice?.(ok(`已创建 Operator「${payload.name}」并完成 Linux/eBPF 隔离配置`));
      }
      setDrawerState({ open: false, mode: 'create', operator: null });
      notifyOperatorsChanged();
      await load();
    } finally {
      setSubmitting(false);
    }
  };

  const handleConfirmDelete = async () => {
    if (!deleteTarget) return;
    setDeleting(true);
    try {
      await apiDel(
        `/api/nodes/${encodeURIComponent(deleteTarget.node_id)}/operators/${encodeURIComponent(deleteTarget.id)}?purge_home=${purgeHome ? 'true' : 'false'}`,
      );
      onNotice?.(ok(`已删除 Operator「${deleteTarget.name}」${purgeHome ? '并清理家目录' : '（家目录已归档保留）'}`));
      setDeleteTarget(null);
      setPurgeHome(false);
      notifyOperatorsChanged();
      await load();
    } catch (e) {
      onNotice?.(err(`删除 Operator 失败：${e?.message || ''}`));
    } finally {
      setDeleting(false);
    }
  };

  const columns = [
    {
      title: '节点 / Operator',
      key: 'identity',
      width: 220,
      render: (_, op) => (
        <Space orientation="vertical" size={2}>
          <Space size={6} wrap>
            <strong>{op.node_name || op.node_id}</strong>
            <span>/</span>
            <strong>{op.name}</strong>
            {!op.node_online ? <Tag color="default">离线</Tag> : null}
          </Space>
          <Space size={4}>
            {op.role === 'root'
              ? <Tag color="volcano">内置不可删</Tag>
              : <Tag color="green">隔离用户</Tag>}
          </Space>
        </Space>
      ),
    },
    {
      title: 'Linux 身份 & 家目录',
      key: 'linux',
      width: 210,
      render: (_, op) => (
        <div style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
          <div>{op.linux_username} {typeof op.uid === 'number' ? `(${op.uid}:${op.gid ?? op.uid})` : ''}</div>
          <div style={{ color: 'var(--oc-text-secondary, #64748b)' }}>{op.home_dir}</div>
        </div>
      ),
    },
    {
      title: '目录授权',
      key: 'grants',
      width: 110,
      render: (_, op) => {
        const list = Array.isArray(op.path_grants) ? op.path_grants : [];
        if (op.role === 'root') return <Tag color="orange">宿主机全权限</Tag>;
        if (!list.length) return <span style={{ color: 'var(--oc-text-secondary, #64748b)' }}>仅家目录</span>;
        return (
          <Tooltip title={list.map((g) => `${g.mode.toUpperCase()} ${g.path}`).join('\n')}>
            <Tag color="geekblue">{list.length} 处 ACL</Tag>
          </Tooltip>
        );
      },
    },
    {
      title: 'eBPF L4/L7 网络策略',
      key: 'egress',
      width: 220,
      render: (_, op) => {
        const mode = op.egress_mode || 'full';
        const color = mode === 'deny_all' ? 'red' : (mode === 'enforced' ? 'blue' : 'default');
        return (
          <Space orientation="vertical" size={2}>
            <Tag color={color}>{mode === 'deny_all' ? '禁外网' : (mode === 'enforced' ? '白名单' : '全网')}</Tag>
            <span style={{ fontSize: 12, color: 'var(--oc-text-secondary, #64748b)' }}>{summarizeEgressPolicy(op)}</span>
          </Space>
        );
      },
    },
    {
      title: '状态 / 健康',
      key: 'status',
      width: 140,
      render: (_, op) => (
        <Space orientation="vertical" size={2}>
          <Tag color={op.enabled === false ? 'default' : 'success'}>
            {op.enabled === false ? '已停用' : '已启用'}
          </Tag>
          {op.health_error ? <Tag color="error">{op.health_error}</Tag> : null}
        </Space>
      ),
    },
    {
      title: '操作',
      key: 'actions',
      width: 210,
      fixed: 'right',
      render: (_, op) => (
        <Space size={4}>
          <Button
            size="small"
            icon={<AuditOutlined aria-hidden />}
            onClick={() => setAuditTarget(op)}
          >
            审计
          </Button>
          {op.role !== 'root' ? (
            <>
              <Button
                size="small"
                disabled={!canWrite}
                icon={<EditOutlined aria-hidden />}
                onClick={() => setDrawerState({ open: true, mode: 'edit', operator: op })}
              >
                编辑
              </Button>
              <Button
                size="small"
                danger
                disabled={!canWrite}
                icon={<DeleteOutlined aria-hidden />}
                onClick={() => { setDeleteTarget(op); setPurgeHome(false); }}
              >
                删除
              </Button>
            </>
          ) : null}
        </Space>
      ),
    },
  ];

  return (
    <div className="oc-admin-page">
      <AdminToolbar
        search={search}
        onSearch={setSearch}
        placeholder="搜索 Operator / Linux 用户名 / 家目录"
        filters={(
          <Select
            aria-label="按节点筛选"
            style={{ width: 160 }}
            value={nodeFilter}
            onChange={setNodeFilter}
            options={nodeOptions}
          />
        )}
        loading={loading}
        onRefresh={load}
        actions={(
          <Button
            type="primary"
            disabled={!canWrite}
            icon={<PlusOutlined aria-hidden />}
            onClick={() => setDrawerState({ open: true, mode: 'create', operator: null })}
          >
            新建 Operator
          </Button>
        )}
      />

      {!canWrite ? (
        <Alert
          type="info"
          showIcon
          style={{ marginBottom: 12 }}
          title="当前角色为只读视图，仅管理员（admin）可创建、编辑或删除节点 Operator。"
        />
      ) : null}
      {error ? <Alert type="error" showIcon style={{ marginBottom: 12 }} title={error} /> : null}

      <AdminTable
        rowKey="id"
        loading={loading}
        columns={columns}
        dataSource={rows}
        scroll={{ x: 1080 }}
      />

      <AdminHint>
        每台节点内置无限制 root Operator（不可删除）；自定义 Operator 按「一人一 Linux 用户 + POSIX ACL + Linux eBPF 四层/七层隔离」运行，策略修改即时原子热更新并实时同步至 /agent#chat 选择器。
      </AdminHint>

      <OperatorFormDrawer
        open={drawerState.open}
        mode={drawerState.mode}
        operator={drawerState.operator}
        nodes={nodes}
        defaultNodeId={nodeFilter !== 'all' ? nodeFilter : (nodes.find((n) => n.online)?.id || '')}
        submitting={submitting}
        onClose={() => setDrawerState({ open: false, mode: 'create', operator: null })}
        onSubmit={handleDrawerSubmit}
      />

      <OperatorAuditDrawer
        open={Boolean(auditTarget)}
        operator={auditTarget}
        onClose={() => setAuditTarget(null)}
      />

      <Modal
        open={Boolean(deleteTarget)}
        title={deleteTarget ? `确认删除 Operator「${deleteTarget.name}」？` : '确认删除'}
        okText="确认删除"
        okButtonProps={{ danger: true, loading: deleting }}
        cancelText="取消"
        onCancel={() => { setDeleteTarget(null); setPurgeHome(false); }}
        onOk={handleConfirmDelete}
      >
        <Space orientation="vertical" size={10}>
          <div>
            将撤销该 Operator 在节点 <strong>{deleteTarget?.node_name || deleteTarget?.node_id}</strong> 上的 Linux 账号（<code>{deleteTarget?.linux_username}</code>）、POSIX ACL 目录授权与 eBPF 网络规则。
          </div>
          <Checkbox checked={purgeHome} onChange={(e) => setPurgeHome(e.target.checked)}>
            同时彻底清理家目录（<code>{deleteTarget?.home_dir}</code>，不可恢复；不勾选则保留归档）
          </Checkbox>
        </Space>
      </Modal>
    </div>
  );
}

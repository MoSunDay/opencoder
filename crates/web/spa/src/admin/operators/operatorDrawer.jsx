// admin/operators/operatorDrawer.jsx — 创建/编辑节点 Operator 与 eBPF L4/L7 策略抽屉（纯函数无 class）。
import { useEffect, useState } from 'react';
import { Alert, Button, Divider, Drawer, Input, Select, Space, Switch } from 'antd';
import { DeleteOutlined, PlusOutlined } from '@ant-design/icons';
import {
  EGRESS_MODE_OPTIONS,
  L4_PROTO_OPTIONS,
  L7_PROTO_OPTIONS,
  TLS_MODE_OPTIONS,
  emptyL7Rule,
  emptyOperatorForm,
  formToCreatePayload,
  formToPatchPayload,
  operatorToForm,
} from './model.js';

export function OperatorFormDrawer({
  open,
  mode = 'create',
  operator = null,
  nodes = [],
  defaultNodeId = '',
  submitting = false,
  onClose,
  onSubmit,
}) {
  const isEdit = mode === 'edit' && Boolean(operator);
  const [form, setForm] = useState(() => emptyOperatorForm(defaultNodeId));
  const [error, setError] = useState('');

  useEffect(() => {
    if (!open) return;
    setError('');
    setForm(isEdit ? operatorToForm(operator) : emptyOperatorForm(defaultNodeId || nodes[0]?.id || ''));
  }, [open, isEdit, operator, defaultNodeId, nodes]);

  const setField = (key, value) => setForm((prev) => ({ ...prev, [key]: value }));

  const addGrant = () => setField('path_grants', [...form.path_grants, { path: '', mode: 'ro' }]);
  const updateGrant = (idx, patch) => setField(
    'path_grants',
    form.path_grants.map((g, i) => (i === idx ? { ...g, ...patch } : g)),
  );
  const removeGrant = (idx) => setField('path_grants', form.path_grants.filter((_, i) => i !== idx));

  const addL7 = () => setField('l7_rules', [...form.l7_rules, emptyL7Rule()]);
  const updateL7 = (idx, patch) => setField(
    'l7_rules',
    form.l7_rules.map((r, i) => (i === idx ? { ...r, ...patch } : r)),
  );
  const removeL7 = (idx) => setField('l7_rules', form.l7_rules.filter((_, i) => i !== idx));

  const handleSave = async () => {
    setError('');
    try {
      const targetNodeId = isEdit ? operator.node_id : form.node_id;
      if (!targetNodeId) throw new Error('请选择目标执行节点');
      const payload = isEdit ? formToPatchPayload(form) : formToCreatePayload(form);
      await onSubmit({ isEdit, nodeId: targetNodeId, operatorId: operator?.id, payload });
    } catch (e) {
      setError(e?.message || '提交失败');
    }
  };

  return (
    <Drawer
      open={open}
      onClose={onClose}
      size="large"
      title={isEdit ? `编辑 Operator · ${operator.name}` : '新建节点 Operator'}
      destroyOnHidden
      footer={(
        <Space style={{ justifyContent: 'flex-end', width: '100%' }}>
          <Button onClick={onClose}>取消</Button>
          <Button type="primary" loading={submitting} onClick={handleSave}>
            {isEdit ? '保存并热更新策略' : '创建并配置 Linux 隔离'}
          </Button>
        </Space>
      )}
    >
      <Space orientation="vertical" size={12} style={{ width: '100%' }}>
        {error ? <Alert type="error" showIcon title={error} /> : null}

        <div>
          <label className="oc-op-field-label" htmlFor="op-node-select">所属节点</label>
          <Select
            id="op-node-select"
            aria-label="所属节点"
            style={{ width: '100%' }}
            disabled={isEdit}
            value={form.node_id || undefined}
            placeholder="请选择在线节点"
            onChange={(v) => setField('node_id', v)}
            options={(nodes || []).map((n) => ({
              value: n.id,
              label: `${n.name || n.id}${n.online ? '' : '（离线）'}`,
              disabled: !n.online,
            }))}
          />
        </div>

        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
          <div>
            <label className="oc-op-field-label" htmlFor="op-name-input">Operator 名称</label>
            <Input
              id="op-name-input"
              aria-label="Operator 名称"
              disabled={isEdit}
              placeholder="如 dev-alice"
              value={form.name}
              onChange={(e) => setField('name', e.target.value)}
            />
          </div>
          <div>
            <label className="oc-op-field-label" htmlFor="op-linux-user-input">Linux 用户名（可选）</label>
            <Input
              id="op-linux-user-input"
              aria-label="Linux 用户名"
              disabled={isEdit}
              placeholder="留空默认与 Operator 同名（/home/<名称>）"
              value={form.linux_username}
              onChange={(e) => setField('linux_username', e.target.value)}
            />
          </div>
        </div>

        {isEdit ? (
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Switch
              aria-label="启用 Operator"
              checked={form.enabled}
              onChange={(v) => setField('enabled', v)}
            />
            <span>{form.enabled ? '已启用（允许执行会话）' : '已停用（禁止新建会话并撤销 eBPF 规则）'}</span>
          </div>
        ) : null}

        <Divider style={{ margin: '8px 0' }}>额外目录 POSIX ACL 授权（家目录外）</Divider>
        <Space orientation="vertical" size={8} style={{ width: '100%' }}>
          {form.path_grants.map((grant, idx) => (
            <div key={idx} style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
              <Input
                aria-label={`授权目录 ${idx + 1}`}
                placeholder="/srv/shared/project"
                value={grant.path}
                onChange={(e) => updateGrant(idx, { path: e.target.value })}
              />
              <Select
                aria-label={`授权权限 ${idx + 1}`}
                style={{ width: 112, flexShrink: 0 }}
                value={grant.mode}
                onChange={(v) => updateGrant(idx, { mode: v })}
                options={[
                  { value: 'ro', label: '只读 (ro)' },
                  { value: 'rw', label: '读写 (rw)' },
                ]}
              />
              <Button
                aria-label={`移除目录授权 ${idx + 1}`}
                icon={<DeleteOutlined aria-hidden />}
                onClick={() => removeGrant(idx)}
              />
            </div>
          ))}
          <Button size="small" icon={<PlusOutlined aria-hidden />} onClick={addGrant}>
            添加目录授权
          </Button>
        </Space>

        <Divider style={{ margin: '8px 0' }}>Linux eBPF 四层 + 七层出站网络策略（零 iptables）</Divider>
        <div>
          <label className="oc-op-field-label" htmlFor="op-egress-mode">网络策略模式</label>
          <Select
            id="op-egress-mode"
            aria-label="网络策略模式"
            style={{ width: '100%' }}
            value={form.egress_mode}
            onChange={(v) => setField('egress_mode', v)}
            options={EGRESS_MODE_OPTIONS}
          />
        </div>

        {form.egress_mode === 'enforced' ? (
          <Space orientation="vertical" size={10} style={{ width: '100%' }}>
            <div>
              <label className="oc-op-field-label" htmlFor="op-l4-cidrs">L4 白名单 CIDR（每行或逗号分隔）</label>
              <Input.TextArea
                id="op-l4-cidrs"
                aria-label="L4 白名单 CIDR"
                rows={2}
                placeholder="10.20.0.0/16, 203.0.113.10/32"
                value={form.l4_cidrs_text}
                onChange={(e) => setField('l4_cidrs_text', e.target.value)}
              />
            </div>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 140px', gap: 10 }}>
              <div>
                <label className="oc-op-field-label" htmlFor="op-l4-ports">L4 允许端口/区间（留空为全端口）</label>
                <Input
                  id="op-l4-ports"
                  aria-label="L4 允许端口"
                  placeholder="443, 8000-8080"
                  value={form.l4_ports_text}
                  onChange={(e) => setField('l4_ports_text', e.target.value)}
                />
              </div>
              <div>
                <label className="oc-op-field-label" htmlFor="op-l4-proto">传输协议</label>
                <Select
                  id="op-l4-proto"
                  aria-label="L4 传输协议"
                  style={{ width: '100%' }}
                  value={form.l4_proto}
                  onChange={(v) => setField('l4_proto', v)}
                  options={L4_PROTO_OPTIONS}
                />
              </div>
            </div>
            <Space wrap size={16}>
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                <Switch size="small" checked={form.l4_allow_dns} onChange={(v) => setField('l4_allow_dns', v)} />
                允许 DNS (53)
              </label>
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                <Switch size="small" checked={form.l4_block_private_ssrf} onChange={(v) => setField('l4_block_private_ssrf', v)} />
                阻断私网/元数据 SSRF
              </label>
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                <Switch size="small" checked={form.l4_block_quic} onChange={(v) => setField('l4_block_quic', v)} />
                阻断 UDP/443 QUIC
              </label>
            </Space>

            <Divider style={{ margin: '4px 0' }} plain>L7 HTTP/1.1 · HTTP/2 · gRPC · TLS 规则</Divider>
            {form.l7_rules.map((rule, idx) => (
              <div
                key={idx}
                style={{
                  border: '1px solid var(--oc-border, #e2e8f0)',
                  borderRadius: 8,
                  padding: 10,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 8,
                }}
              >
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                  <strong>L7 规则 #{idx + 1}</strong>
                  <Button
                    size="small"
                    danger
                    type="text"
                    aria-label={`删除 L7 规则 ${idx + 1}`}
                    icon={<DeleteOutlined aria-hidden />}
                    onClick={() => removeL7(idx)}
                  />
                </div>
                <Input
                  aria-label={`L7 域名 ${idx + 1}`}
                  placeholder="允许域名（逗号分隔，如 api.github.com, *.example.com）"
                  value={rule.hostsText}
                  onChange={(e) => updateL7(idx, { hostsText: e.target.value })}
                />
                <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                  <Input
                    aria-label={`L7 方法 ${idx + 1}`}
                    placeholder="HTTP 方法（如 GET, POST；留空任意）"
                    value={rule.methodsText}
                    onChange={(e) => updateL7(idx, { methodsText: e.target.value })}
                  />
                  <Input
                    aria-label={`L7 路径前缀 ${idx + 1}`}
                    placeholder="路径前缀（如 /v1, /api；留空任意）"
                    value={rule.pathsText}
                    onChange={(e) => updateL7(idx, { pathsText: e.target.value })}
                  />
                </div>
                <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                  <Select
                    aria-label={`L7 协议 ${idx + 1}`}
                    mode="multiple"
                    value={rule.protocols}
                    onChange={(v) => updateL7(idx, { protocols: v })}
                    options={L7_PROTO_OPTIONS}
                  />
                  <Select
                    aria-label={`L7 TLS 模式 ${idx + 1}`}
                    value={rule.tls_mode}
                    onChange={(v) => updateL7(idx, { tls_mode: v })}
                    options={TLS_MODE_OPTIONS}
                  />
                </div>
              </div>
            ))}
            <Button size="small" icon={<PlusOutlined aria-hidden />} onClick={addL7}>
              添加 L7 HTTP/HTTP2/TLS 规则
            </Button>
          </Space>
        ) : null}
      </Space>
    </Drawer>
  );
}

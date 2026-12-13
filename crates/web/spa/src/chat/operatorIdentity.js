// chat/operatorIdentity.js — Operator 会话绑定、欢迎页与状态栏纯函数格式化（严禁 class）。

/// 仅对真实注册的 Operator（非旧版单测兜底合成项）附带 operator_id。
export function effectiveOperatorId(operator) {
  if (!operator || !operator.id || operator.synthetic) return null;
  return operator.id;
}

/// 构造按节点与 Operator 隔离过滤的会话列表 / 批量清理 URL。
export function buildDialogsQueryUrl(nodeId, kind = 'operator', operatorId = null) {
  const base = '/api/nodes/' + encodeURIComponent(nodeId) + '/dialogs?kind=' + encodeURIComponent(kind);
  return operatorId ? `${base}&operator_id=${encodeURIComponent(operatorId)}` : base;
}

/// 构造 POST /api/sessions 请求体，严格携带当前选中的 operator_id。
export function buildSessionCreatePayload({ id, nodeId, operatorId, agent, prompt, images = [] }) {
  const body = { id, node_id: nodeId, agent, prompt };
  if (operatorId) body.operator_id = operatorId;
  if (Array.isArray(images) && images.length) body.images = images;
  return body;
}

/// 生成欢迎页上下文主标题：`node · operator (uid)`。
export function formatOperatorHeaderLine(operator, fallbackNode = '') {
  if (!operator) return fallbackNode || '';
  const node = operator.node_name || operator.node_id || fallbackNode;
  const name = operator.name || operator.linux_username || operator.id;
  const uidPart = typeof operator.uid === 'number' ? ` (uid ${operator.uid})` : '';
  return node ? `${node} · ${name}${uidPart}` : `${name}${uidPart}`;
}

/// 生成欢迎页 eBPF 网络隔离策略摘要。
export function formatOperatorEgressSummary(operator) {
  if (!operator) return '';
  const mode = operator.egress_mode || operator.egress_policy?.mode || 'full';
  if (operator.role === 'root') return '全网放行（root 无限制豁免）';
  if (mode === 'full') return '全网放行';
  if (mode === 'deny_all') return '禁止外联（eBPF L4 全阻断）';
  if (mode === 'enforced') {
    const l4Count = Array.isArray(operator.egress_policy?.l4?.cidrs)
      ? operator.egress_policy.l4.cidrs.length
      : 0;
    const l7Count = Array.isArray(operator.egress_policy?.l7)
      ? operator.egress_policy.l7.length
      : 0;
    if (l4Count > 0 || l7Count > 0) {
      return `eBPF 白名单（L4 ${l4Count} 条 · L7 ${l7Count} 条）`;
    }
    return 'eBPF L4/L7 白名单管控';
  }
  return mode;
}

/// 生成状态栏极简 TUI 身份角标（@operator）与悬浮详情。
export function formatOperatorStatusChip(operator) {
  if (!operator || !operator.name) return null;
  const header = formatOperatorHeaderLine(operator);
  const home = operator.home_dir || (operator.role === 'root' ? '/root' : '');
  const egress = formatOperatorEgressSummary(operator);
  return {
    label: `@${operator.name}`,
    isRoot: operator.role === 'root',
    tooltip: [header, home ? `HOME ${home}` : '', egress].filter(Boolean).join(' · '),
  };
}

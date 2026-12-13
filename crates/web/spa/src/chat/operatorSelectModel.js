// chat/operatorSelectModel.js — Operator 选择器纯函数数据模型（严禁 class）。
import { canUseNode } from '../fleet/model.js';

export const ROLE_BADGE = {
  root: { label: 'root · 无限制', tone: 'root' },
  isolated: { label: '隔离用户', tone: 'isolated' },
};

export const EGRESS_BADGE = {
  full: { label: '全网', tone: 'full' },
  deny_all: { label: '禁外网', tone: 'deny' },
  enforced: { label: '白名单', tone: 'enforced' },
};

export function roleBadgeFor(role) {
  return ROLE_BADGE[role] || ROLE_BADGE.isolated;
}

export function egressBadgeFor(mode) {
  return EGRESS_BADGE[mode] || EGRESS_BADGE.full;
}

export function rootOperatorIdForNode(nodeId) {
  return `op-root-${nodeId}`;
}

/// 当 /api/operators 尚未返回或仅存在节点快照时，为每个节点合成内置 root Operator 兜底。
export function synthesizeFallbackGroups(nodes = []) {
  return (Array.isArray(nodes) ? nodes : [])
    .filter((n) => n && n.id)
    .map((node) => {
      const nodeName = node.name || node.id;
      const online = Boolean(node.online);
      return {
        node_id: node.id,
        node_name: nodeName,
        online,
        ready: Boolean(node.snapshot?.ready),
        operators: [
          {
            id: rootOperatorIdForNode(node.id),
            node_id: node.id,
            node_name: nodeName,
            node_online: online,
            name: 'root',
            role: 'root',
            linux_username: 'root',
            uid: 0,
            home_dir: '/root',
            egress_mode: 'full',
            path_grant_count: 0,
            enabled: true,
            health_error: null,
            synthetic: true,
          },
        ],
      };
    });
}

/// 合并 GET /api/operators 分组与实时 /api/nodes 在线/就绪状态，返回规范化分组列表。
export function mergeOperatorGroups(apiGroups = [], nodes = []) {
  const nodeList = Array.isArray(nodes) ? nodes : [];
  const nodeById = new Map(nodeList.filter((n) => n?.id).map((n) => [n.id, n]));
  const rawGroups = Array.isArray(apiGroups) && apiGroups.length > 0
    ? apiGroups
    : synthesizeFallbackGroups(nodeList);

  return rawGroups
    .filter((g) => g && g.node_id)
    .map((group) => {
      const liveNode = nodeById.get(group.node_id);
      const nodeName = liveNode?.name || group.node_name || group.node_id;
      const online = liveNode ? Boolean(liveNode.online) : Boolean(group.online);
      const ready = liveNode ? Boolean(liveNode.snapshot?.ready) : online;
      const ops = (Array.isArray(group.operators) ? group.operators : [])
        .filter((op) => op && op.id)
        .map((op) => ({
          ...op,
          node_id: op.node_id || group.node_id,
          node_name: nodeName,
          node_online: online,
          node_ready: ready,
          role: op.role || (op.name === 'root' ? 'root' : 'isolated'),
          egress_mode: op.egress_mode || 'full',
          enabled: op.enabled !== false,
        }));
      return {
        node_id: group.node_id,
        node_name: nodeName,
        online,
        ready,
        operators: ops,
      };
    });
}

export function flattenOperators(groups = []) {
  return (Array.isArray(groups) ? groups : []).flatMap((g) => (
    Array.isArray(g?.operators) ? g.operators : []
  ));
}

export function isOperatorSelectable(op, nodes = []) {
  if (!op || !op.id || !op.node_id) return false;
  if (op.enabled === false) return false;
  if (op.health_error) return false;
  if (op.node_online === false) return false;
  const nodeList = Array.isArray(nodes) ? nodes : [];
  if (nodeList.some((n) => n?.id === op.node_id)) {
    return canUseNode(nodeList, op.node_id, 'operator');
  }
  return op.node_ready !== false;
}

export function formatOperatorTriggerLabel(op) {
  if (!op) return '';
  const nodeLabel = op.node_name || op.node_id || '';
  const opLabel = op.name || op.linux_username || op.id || '';
  return nodeLabel ? `${nodeLabel} / ${opLabel}` : opLabel;
}

function groupStatusSuffix(group, nodes) {
  if (!group.online) return '（离线）';
  const nodeList = Array.isArray(nodes) ? nodes : [];
  const live = nodeList.find((n) => n?.id === group.node_id);
  if (live && !live.snapshot?.ready) return '（未就绪）';
  if (live && Array.isArray(live.kinds) && !live.kinds.includes('operator')) return '（不支持）';
  return '';
}

/// 构造 Ant Design Select OptGroup 分组选项（离线/未就绪/禁用/健康异常项置灰禁用）。
export function buildOperatorSelectGroups(groups = [], nodes = []) {
  return (Array.isArray(groups) ? groups : [])
    .filter((g) => g && Array.isArray(g.operators) && g.operators.length > 0)
    .map((group) => {
      const suffix = groupStatusSuffix(group, nodes);
      return {
        key: group.node_id,
        label: `${group.node_name}${suffix}`,
        title: `${group.node_name}${suffix}`,
        nodeOffline: !group.online,
        options: group.operators.map((op) => ({
          value: op.id,
          label: formatOperatorTriggerLabel(op),
          searchText: [
            op.node_name,
            op.node_id,
            op.name,
            op.linux_username,
            op.role,
            op.egress_mode,
            roleBadgeFor(op.role).label,
            egressBadgeFor(op.egress_mode).label,
          ]
            .filter(Boolean)
            .join(' ')
            .toLowerCase(),
          disabled: !isOperatorSelectable(op, nodes),
          operator: op,
        })),
      };
    });
}

/// 支持按精确 operator_id 或 `<node_name>/<op_name>` / `<node_id>/<op_name>` 查找。
export function findOperatorByRef(operators = [], ref = null) {
  const clean = typeof ref === 'string' ? ref.trim() : '';
  if (!clean || !Array.isArray(operators)) return null;
  const exact = operators.find((op) => op && op.id === clean);
  if (exact) return exact;
  if (clean.includes('/')) {
    const [nodePart, opPart] = clean.split('/', 2).map((s) => s.trim());
    return operators.find((op) => (
      op
      && (op.node_name === nodePart || op.node_id === nodePart)
      && (op.name === opPart || op.linux_username === opPart)
    )) || null;
  }
  return null;
}

/// 选出指定节点的默认可用 Operator（优先复用 preferredOpId；否则优先首个可用隔离用户，兜底 root）。
export function defaultOperatorForNode(operators = [], nodeId = null, nodes = [], preferredOpId = null) {
  if (!nodeId || !Array.isArray(operators)) return null;
  const onNode = operators.filter((op) => op && op.node_id === nodeId && isOperatorSelectable(op, nodes));
  if (!onNode.length) return null;
  if (preferredOpId) {
    const kept = onNode.find((op) => op.id === preferredOpId);
    if (kept) return kept;
  }
  return onNode.find((op) => op.role !== 'root') || onNode[0];
}

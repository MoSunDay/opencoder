// chat/operatorMemory.js — Operator 选择持久化记忆、默认解析与不可用诊断（纯函数，无 class）。
import { findNodeByIdOrName, readStoredNodeId, writeStoredNodeId } from './nodeMemory.js';
import {
  defaultOperatorForNode,
  findOperatorByRef,
  isOperatorSelectable,
} from './operatorSelectModel.js';

export const CHAT_OPERATOR_STORAGE_KEY = 'oc_chat_operator';

function resolveStorage(storage) {
  if (storage !== undefined) return storage;
  try {
    return globalThis.localStorage || null;
  } catch {
    return null;
  }
}

export function readStoredOperatorId(storage) {
  const store = resolveStorage(storage);
  if (!store) return null;
  try {
    const raw = store.getItem(CHAT_OPERATOR_STORAGE_KEY);
    if (typeof raw !== 'string') return null;
    const trimmed = raw.trim();
    if (!trimmed) return null;
    if (trimmed.startsWith('"')) {
      const parsed = JSON.parse(trimmed);
      return typeof parsed === 'string' && parsed.trim() ? parsed.trim() : null;
    }
    return trimmed;
  } catch {
    return null;
  }
}

export function writeStoredOperatorId(operatorId, nodeId = null, storage) {
  const store = resolveStorage(storage);
  if (!store) return;
  try {
    const clean = typeof operatorId === 'string' ? operatorId.trim() : '';
    if (clean) store.setItem(CHAT_OPERATOR_STORAGE_KEY, clean);
    else store.removeItem(CHAT_OPERATOR_STORAGE_KEY);
  } catch {
    // Private browsing or quota errors degrade to in-memory selection.
  }
  if (nodeId !== undefined) {
    writeStoredNodeId(nodeId, storage);
  }
}

/// 按优先级解析首次进入或列表更新后的默认 Operator：
///   1. URL `?operator=<id|node/name>`（仅当可用）；
///   2. 旧版 URL `?node=<id|name>`（自动映射到该节点默认可用 Operator）；
///   3. localStorage 记忆的 `oc_chat_operator`（仅当可用）；
///   4. 旧版 localStorage 记忆的 `oc_chat_node`（映射到该节点默认可用 Operator）；
///   5. 全舰队恰好仅存在 1 个可用 Operator 时自动选中，实现 1-tap 直达输入；
///   6. 其余返回 null，交由用户显式挑选。
export function resolveDefaultOperatorId({
  operators = [],
  nodes = [],
  preferredOperatorId = null,
  preferredNodeRef = null,
  storedOperatorId = null,
  storedNodeId = null,
} = {}) {
  const list = Array.isArray(operators) ? operators : [];
  if (!list.length) return null;

  if (preferredOperatorId) {
    const matched = findOperatorByRef(list, preferredOperatorId);
    if (matched && isOperatorSelectable(matched, nodes)) return matched.id;
  }

  if (preferredNodeRef) {
    const matchedNode = findNodeByIdOrName(nodes, preferredNodeRef);
    const targetNodeId = matchedNode?.id
      || list.find((op) => op.node_id === preferredNodeRef || op.node_name === preferredNodeRef)?.node_id
      || null;
    const picked = defaultOperatorForNode(list, targetNodeId, nodes, storedOperatorId);
    if (picked) return picked.id;
  }

  if (storedOperatorId) {
    const matched = findOperatorByRef(list, storedOperatorId);
    return (matched && isOperatorSelectable(matched, nodes)) ? matched.id : null;
  }

  if (storedNodeId) {
    const matchedNode = findNodeByIdOrName(nodes, storedNodeId);
    const targetNodeId = matchedNode?.id || storedNodeId;
    const picked = defaultOperatorForNode(list, targetNodeId, nodes);
    return picked ? picked.id : null;
  }

  const selectable = list.filter((op) => isOperatorSelectable(op, nodes));
  return selectable.length === 1 ? selectable[0].id : null;
}

export function readStoredSelection(storage) {
  return {
    storedOperatorId: readStoredOperatorId(storage),
    storedNodeId: readStoredNodeId(storage),
  };
}

/// 已选 Operator 掉线、被停用或健康异常时的用户引导文案（保留草稿）。
export function describeOperatorUnavailable(operator, nodes = [], error = '') {
  if (error || !operator) return null;
  const label = `${operator.node_name || operator.node_id} / ${operator.name || operator.id}`;
  const liveNode = (Array.isArray(nodes) ? nodes : []).find((n) => n?.id === operator.node_id);
  if (operator.node_online === false || (liveNode && !liveNode.online)) {
    return `Operator「${label}」所在节点已离线，未发送的输入草稿已保留，请切换到其他在线 Operator 后继续。`;
  }
  if (liveNode && !liveNode.snapshot?.ready) {
    return `Operator「${label}」所在节点尚未就绪，未发送的输入草稿已保留，请稍候或切换其他可用 Operator。`;
  }
  if (operator.enabled === false) {
    return `Operator「${label}」当前已停用，未发送的输入草稿已保留，请切换其他可用 Operator。`;
  }
  if (operator.health_error) {
    return `Operator「${label}」隔离状态异常（${operator.health_error}），已阻断派发，请切换其他 Operator 或联系管理员排查。`;
  }
  return null;
}

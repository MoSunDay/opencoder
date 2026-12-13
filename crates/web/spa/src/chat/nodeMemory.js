import { useCallback, useEffect, useRef, useState } from 'react';
// chat/nodeMemory.js — 执行节点记忆、唯一在线节点自动绑定与不可用说明（纯函数，无 class）。
import { canUseNode } from '../fleet/model.js';

export const CHAT_NODE_STORAGE_KEY = 'oc_chat_node';

function resolveStorage(storage) {
  if (storage !== undefined) return storage;
  try {
    return globalThis.localStorage || null;
  } catch {
    return null;
  }
}

/// 读取持久化节点 ID。兼容纯字符串与 JSON 字符串（避免历史写入差异导致异常），
/// 损坏或不可读写时收敛为 null，不抛错。
export function readStoredNodeId(storage) {
  const store = resolveStorage(storage);
  if (!store) return null;
  try {
    const raw = store.getItem(CHAT_NODE_STORAGE_KEY);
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

/// 持久化最近显式选择的执行节点 ID；空值清除记录，存储不可用时静默降级。
export function writeStoredNodeId(nodeId, storage) {
  const store = resolveStorage(storage);
  if (!store) return;
  try {
    const clean = typeof nodeId === 'string' ? nodeId.trim() : '';
    if (clean) store.setItem(CHAT_NODE_STORAGE_KEY, clean);
    else store.removeItem(CHAT_NODE_STORAGE_KEY);
  } catch {
    // Storage can be disabled (private browsing / quota); selection still works in memory.
  }
}

/// 计算首次进入或节点列表到达时的默认执行节点：
/// 1. 存在记忆节点 ID：仅当该节点在线且对当前模式可执行时自动恢复；离线/不兼容不静默切走。
/// 2. 无记忆节点 ID：若当前模式恰好只有唯一一个在线可执行节点，自动选中实现 1-tap 直达输入。
/// 3. 其余情况返回 null，交由用户显式挑选。
export function resolveDefaultNodeId(nodes = [], kind = null, storedId = null) {
  const list = Array.isArray(nodes) ? nodes : [];
  if (storedId) {
    return canUseNode(list, storedId, kind) ? storedId : null;
  }
  const usable = list.filter((node) => node?.id && canUseNode(list, node.id, kind));
  return usable.length === 1 ? usable[0].id : null;
}

/// 生成已选节点掉线/未就绪/模式不兼容时的引导说明，明确告知已保留输入草稿。
export function describeNodeUnavailable(nodes = [], nodeSel = null, kind = null, nodesError = '') {
  if (nodesError || !nodeSel) return null;
  const list = Array.isArray(nodes) ? nodes : [];
  const node = list.find((item) => item?.id === nodeSel);
  const label = node?.name || nodeSel;
  if (!node || !node.online) {
    return `节点「${label}」当前已离线，未发送的输入草稿已保留，请切换到其他在线节点后继续。`;
  }
  if (!node.snapshot?.ready) {
    return `节点「${label}」尚未就绪，未发送的输入草稿已保留，请稍候或切换到其他可用节点。`;
  }
  if (kind && !node.kinds?.includes(kind)) {
    return `节点「${label}」不支持当前模式，未发送的输入草稿已保留，请切换支持该模式的节点。`;
  }
  return null;
}

/// 管理当前选中的执行节点：显式切换时落盘，初始为空且节点列表到达时按记忆/唯一在线规则自动绑定。
export function findNodeByIdOrName(nodes = [], key = null) {
  if (!key || !Array.isArray(nodes)) return null;
  return nodes.find((n) => n && n.id === key) || nodes.find((n) => n && n.name === key) || null;
}

export function useChatNodeSelection(nodes, modeKind, preferredNodeId = null) {
  const [nodeSel, setNodeSel] = useState(null);
  const appliedPreferredRef = useRef(null);
  const handleNodeChange = useCallback((nextId) => {
    const clean = nextId || null;
    setNodeSel(clean);
    writeStoredNodeId(clean);
  }, []);
  useEffect(() => {
    if (!nodes.length) return;
    if (preferredNodeId && appliedPreferredRef.current !== preferredNodeId) {
      const matched = findNodeByIdOrName(nodes, preferredNodeId);
      const targetId = matched?.id || preferredNodeId;
      if (canUseNode(nodes, targetId, modeKind)) {
        appliedPreferredRef.current = preferredNodeId;
        setNodeSel(targetId);
        writeStoredNodeId(targetId);
        return;
      }
    }
    if (nodeSel) return;
    const autoNode = resolveDefaultNodeId(nodes, modeKind, readStoredNodeId());
    if (autoNode) setNodeSel(autoNode);
  }, [nodes, nodeSel, modeKind, preferredNodeId]);
  return { nodeSel, handleNodeChange };
}

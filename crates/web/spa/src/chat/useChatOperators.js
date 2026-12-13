// chat/useChatOperators.js — 加载 /api/operators 并联动记忆与 URL `?operator=` 参数（纯函数无 class）。
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { apiGet } from '../api.js';
import { parseChatDeepLink, withChatOperator } from './chatDeepLink.js';
import {
  readStoredSelection,
  resolveDefaultOperatorId,
  writeStoredOperatorId,
} from './operatorMemory.js';
import {
  buildOperatorSelectGroups,
  defaultOperatorForNode,
  findOperatorByRef,
  flattenOperators,
  isOperatorSelectable,
  mergeOperatorGroups,
} from './operatorSelectModel.js';

function syncOperatorUrl(operatorId) {
  if (typeof window === 'undefined') return;
  try {
    const onChatRoute = Boolean(
      parseChatDeepLink(window.location.search, window.location.hash, window.location.pathname)
      || window.location.pathname.endsWith('/agent'),
    );
    if (!onChatRoute) return;
    const nextHref = withChatOperator(window.location.href, operatorId);
    if (nextHref && nextHref !== window.location.pathname + window.location.search + window.location.hash) {
      window.history.replaceState(window.history.state, '', nextHref);
    }
  } catch {
    // Ignore history restrictions in synthetic test environments.
  }
}

export function useChatOperators(nodes = [], initialDeepLink = null) {
  const [apiGroups, setApiGroups] = useState([]);
  const [operatorsError, setOperatorsError] = useState('');
  const [operatorSel, setOperatorSel] = useState(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const appliedDeepLinkRef = useRef(false);

  const nodesFingerprint = useMemo(
    () => (Array.isArray(nodes) ? nodes.map((n) => `${n.id}:${n.online ? 1 : 0}:${n.snapshot?.ready ? 1 : 0}`).join('|') : ''),
    [nodes],
  );

  useEffect(() => {
    let active = true;
    apiGet('/api/operators')
      .then((res) => {
        if (!active) return;
        const groups = Array.isArray(res?.groups) ? res.groups : [];
        setApiGroups(groups);
        setOperatorsError('');
      })
      .catch((error) => {
        if (!active) return;
        // 兼容未提供 /api/operators 的旧控制面或单测：静默降级为节点内置 root 列表。
        setApiGroups([]);
        setOperatorsError(nodes.length ? '' : (error?.message || ''));
      });
    return () => { active = false; };
  }, [nodesFingerprint, refreshTick]);

  useEffect(() => {
    if (typeof window === 'undefined') return undefined;
    const onChanged = () => setRefreshTick((n) => n + 1);
    window.addEventListener('opencoder:operators-changed', onChanged);
    return () => window.removeEventListener('opencoder:operators-changed', onChanged);
  }, []);

  const groups = useMemo(() => mergeOperatorGroups(apiGroups, nodes), [apiGroups, nodes]);
  const operators = useMemo(() => flattenOperators(groups), [groups]);
  const selectGroups = useMemo(() => buildOperatorSelectGroups(groups, nodes), [groups, nodes]);

  const selectedOperator = useMemo(
    () => (operatorSel ? findOperatorByRef(operators, operatorSel) : null),
    [operators, operatorSel],
  );

  const handleOperatorChange = useCallback((nextOpId) => {
    const clean = nextOpId || null;
    setOperatorSel(clean);
    const matched = clean ? findOperatorByRef(operators, clean) : null;
    writeStoredOperatorId(clean, matched?.node_id || null);
    syncOperatorUrl(clean);
  }, [operators]);

  const handleSelectNodeDefault = useCallback((nodeId) => {
    if (!nodeId) return;
    const picked = defaultOperatorForNode(operators, nodeId, nodes, operatorSel);
    if (picked) handleOperatorChange(picked.id);
  }, [operators, nodes, operatorSel, handleOperatorChange]);

  useEffect(() => {
    if (!operators.length) return;
    const { storedOperatorId, storedNodeId } = readStoredSelection();

    if (!appliedDeepLinkRef.current && (initialDeepLink?.operator || initialDeepLink?.node)) {
      const fromUrl = resolveDefaultOperatorId({
        operators,
        nodes,
        preferredOperatorId: initialDeepLink?.operator || null,
        preferredNodeRef: initialDeepLink?.node || null,
        storedOperatorId,
        storedNodeId: null,
      });
      if (fromUrl) {
        appliedDeepLinkRef.current = true;
        const matched = findOperatorByRef(operators, fromUrl);
        setOperatorSel(fromUrl);
        writeStoredOperatorId(fromUrl, matched?.node_id || null);
        if (initialDeepLink?.node && !initialDeepLink?.operator) {
          syncOperatorUrl(fromUrl);
        }
        return;
      }
    }

    if (operatorSel) return;
    const autoId = resolveDefaultOperatorId({
      operators,
      nodes,
      storedOperatorId,
      storedNodeId,
    });
    if (autoId) setOperatorSel(autoId);
  }, [operators, nodes, operatorSel, initialDeepLink]);

  const operatorReady = Boolean(selectedOperator && isOperatorSelectable(selectedOperator, nodes));
  const nodeSel = selectedOperator?.node_id || null;

  return {
    groups,
    operators,
    selectGroups,
    operatorSel,
    selectedOperator,
    nodeSel,
    operatorReady,
    operatorsError,
    handleOperatorChange,
    handleSelectNodeDefault,
  };
}

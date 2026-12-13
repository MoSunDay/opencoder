// chat/useChatCatalogs.js — 读取当前节点技能与全局注册 Agent 目录。
import { useCallback, useEffect, useRef, useState } from 'react';
import { apiGet } from '../api.js';
import { err } from '../notice.js';
import { buildDialogsQueryUrl } from './operatorIdentity.js';

export function useChatCatalogs(nodeSel, onNotice) {
  const [skills, setSkills] = useState([]);
  const [agents, setAgents] = useState([]);
  const [workspaceFiles, setWorkspaceFiles] = useState([]);

  useEffect(() => {
    let alive = true;
    setSkills([]);
    if (!nodeSel) return undefined;
    apiGet('/api/skills?node_id=' + encodeURIComponent(nodeSel)).then((j) => {
      if (alive) setSkills((j && j.skills) || []);
    }).catch((e) => { if (alive) onNotice?.(err('读取节点技能失败: ' + e.message)); });
    return () => { alive = false; };
  }, [nodeSel, onNotice]);

  useEffect(() => {
    let alive = true;
    setWorkspaceFiles([]);
    if (!nodeSel) return undefined;
    apiGet('/api/workspace/files?node_id=' + encodeURIComponent(nodeSel) + '&limit=500').then((j) => {
      if (alive) setWorkspaceFiles(Array.isArray(j && j.files) ? j.files : []);
    }).catch(() => {
      if (alive) setWorkspaceFiles([]);
    });
    return () => { alive = false; };
  }, [nodeSel]);

  useEffect(() => {
    let alive = true;
    apiGet('/api/agents').then((j) => {
      if (alive) setAgents((j && j.agents) || []);
    }).catch((e) => { if (alive) onNotice?.(err('读取 agent 列表失败: ' + e.message)); });
    return () => { alive = false; };
  }, [onNotice]);

  return { skills, agents, workspaceFiles };
}

/// 加载指定节点与泳道模式下的会话列表（带请求代号防乱序覆盖）。
export function useDialogsList({ modeKind, selectionRef, aliveRef, onNotice }) {
  const [dialogs, setDialogs] = useState([]);
  const [dialogsLoading, setDialogsLoading] = useState(false);
  const requestRef = useRef(0);

  const loadDialogs = useCallback(async (nodeId, kind = modeKind, operatorId = null) => {
    const curOp = selectionRef.current.operator ?? null;
    if (selectionRef.current.node !== nodeId || selectionRef.current.kind !== kind || curOp !== (operatorId ?? null)) return;
    const request = ++requestRef.current;
    const current = () => aliveRef.current && requestRef.current === request
      && selectionRef.current.node === nodeId
      && selectionRef.current.kind === kind
      && (selectionRef.current.operator ?? null) === (operatorId ?? null);
    setDialogs([]);
    if (!nodeId) { setDialogsLoading(false); return; }
    setDialogsLoading(true);
    try {
      const j = await apiGet(buildDialogsQueryUrl(nodeId, kind, operatorId));
      if (current()) setDialogs(j?.dialogs || []);
    } catch (e) {
      if (current()) onNotice?.(err('获取会话失败: ' + e.message));
    } finally {
      if (current()) setDialogsLoading(false);
    }
  }, [modeKind, selectionRef, aliveRef, onNotice]);

  return { dialogs, setDialogs, dialogsLoading, loadDialogs };
}

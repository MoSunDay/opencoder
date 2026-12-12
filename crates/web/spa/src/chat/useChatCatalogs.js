// chat/useChatCatalogs.js — 读取当前节点技能与全局注册 Agent 目录。
import { useEffect, useState } from 'react';
import { apiGet } from '../api.js';
import { err } from '../notice.js';

export function useChatCatalogs(nodeSel, onNotice) {
  const [skills, setSkills] = useState([]);
  const [agents, setAgents] = useState([]);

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
    apiGet('/api/agents').then((j) => {
      if (alive) setAgents((j && j.agents) || []);
    }).catch((e) => { if (alive) onNotice?.(err('读取 agent 列表失败: ' + e.message)); });
    return () => { alive = false; };
  }, [onNotice]);

  return { skills, agents };
}

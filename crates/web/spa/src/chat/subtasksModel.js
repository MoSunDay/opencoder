// chat/subtasksModel.js — /subtasks 子任务清单纯函数归一化与摘要格式化（无 React、无 class）。
import { formatRunDuration } from './sessionStatus.js';

export function normalizeSubagentStatus(raw) {
  const value = String(raw || '').toLowerCase();
  if (value === 'completed' || value === 'done') return 'done';
  if (value === 'failed' || value === 'error') return 'error';
  if (value === 'cancelled' || value === 'canceled') return 'cancelled';
  return 'running';
}

/// 合并后端 GET /api/sessions/:id/subagents 持久化记录与前台 stream.turns 实时态。
export function mergeSubtasks(records, liveTurns, nowMs = Date.now()) {
  const byId = new Map();
  if (Array.isArray(liveTurns)) {
    for (const turn of liveTurns) {
      if (turn && turn.kind === 'subagent' && turn.id) {
        byId.set(turn.id, turn);
      }
    }
  }
  const seen = new Set();
  const rows = [];
  if (Array.isArray(records)) {
    for (const rec of records) {
      if (!rec || !rec.id) continue;
      seen.add(rec.id);
      const live = byId.get(rec.id);
      const status = live ? live.status : normalizeSubagentStatus(rec.status);
      const createdAt = Number.isFinite(rec.created_at) ? rec.created_at : (live?.startedAt || null);
      const updatedAt = Number.isFinite(rec.updated_at) ? rec.updated_at : null;
      const durationMs = createdAt !== null
        ? Math.max(0, (status === 'running' ? nowMs : (updatedAt ?? createdAt)) - createdAt)
        : 0;
      const alias = (typeof rec.name === 'string' && rec.name.trim())
        || (typeof live?.name === 'string' && live.name.trim())
        || (typeof rec.kind === 'string' && rec.kind.trim())
        || 'subagent';
      rows.push({
        id: rec.id,
        name: alias,
        kind: (typeof rec.kind === 'string' && rec.kind) || 'subagent',
        status,
        childSessionId: rec.child_session_id || live?.childSessionId || null,
        prompt: String(rec.prompt || live?.prompt || ''),
        summary: String(rec.result || live?.summary || ''),
        ok: rec.ok ?? live?.ok ?? null,
        durationMs,
        durationText: formatRunDuration(durationMs),
        usage: live?.usage || null,
        events: Array.isArray(live?.events) ? live.events : [],
        pendingSay: live?.pendingSay || '',
      });
    }
  }
  // 补充尚未落库或仅在实时流中出现的子任务。
  for (const [id, live] of byId.entries()) {
    if (seen.has(id)) continue;
    const durationMs = live.startedAt ? Math.max(0, nowMs - live.startedAt) : 0;
    rows.push({
      id,
      name: live.name || 'subagent',
      kind: live.name || 'subagent',
      status: live.status || 'running',
      childSessionId: live.childSessionId || null,
      prompt: String(live.prompt || ''),
      summary: String(live.summary || ''),
      ok: live.ok ?? null,
      durationMs,
      durationText: formatRunDuration(durationMs),
      usage: live.usage || null,
      events: Array.isArray(live.events) ? live.events : [],
      pendingSay: live.pendingSay || '',
    });
  }
  return rows;
}

/// 将归一化子任务行转为 SubagentViewModal 所需的 turn 结构。
export function subtaskToTurn(item) {
  if (!item) return null;
  return {
    kind: 'subagent',
    id: item.id,
    name: item.name,
    status: item.status,
    childSessionId: item.childSessionId,
    prompt: item.prompt,
    summary: item.summary,
    ok: item.ok,
    usage: item.usage,
    events: item.events || [],
    pendingSay: item.pendingSay || '',
  };
}

/// 将已完成子任务结果格式化为可追加到主输入框的摘要片段。
export function formatSubtaskSummaryAppend(item) {
  const summary = String(item?.summary || '').trim();
  if (!summary) return '';
  const title = item?.name || item?.id || 'subagent';
  return `【子任务 ${title} 摘要】\n${summary}`;
}

/// 统计当前转录流中已感知的子任务总数与运行中数量（供工具条徽标使用）。
export function subtaskCountsOf(turns) {
  const list = Array.isArray(turns) ? turns : [];
  let total = 0;
  let running = 0;
  for (const t of list) {
    if (t && t.kind === 'subagent') {
      total += 1;
      if (t.status === 'running') running += 1;
    }
  }
  return { total, running };
}

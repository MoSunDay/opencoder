// chat/planReviewModel.js — Plan 审阅与工作区修改摘要纯函数模型（无 React、无 class）。
import { clearGate } from './sessionGates.js';

const FILE_MODIFY_TOOLS = new Set([
  'edit',
  'edit_file',
  'write',
  'write_file',
  'create_file',
  'patch',
  'apply_patch',
  'str_replace',
  'multi_edit',
  'delete',
  'delete_file',
  'remove_file',
]);

function normalizePath(raw) {
  if (typeof raw !== 'string') return '';
  return raw.trim().replace(/^\.\//, '').replace(/\\/g, '/');
}

function parseInputObject(raw) {
  if (!raw) return null;
  if (typeof raw === 'object') return raw;
  if (typeof raw !== 'string') return null;
  try {
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === 'object' ? parsed : null;
  } catch {
    return null;
  }
}

function extractPatchPaths(text) {
  if (typeof text !== 'string') return [];
  const matches = [];
  const re = /^\*\*\* (?:Update|Add|Delete) File:\s*(.+)$/gm;
  let m = re.exec(text);
  while (m) {
    const p = normalizePath(m[1]);
    if (p) matches.push(p);
    m = re.exec(text);
  }
  return matches;
}

function extractCallPaths(call) {
  const out = [];
  const obj = parseInputObject(call && call.input);
  if (obj) {
    for (const key of ['path', 'file_path', 'target_file', 'file', 'filepath', 'destination']) {
      const p = normalizePath(obj[key]);
      if (p) out.push(p);
    }
    if (Array.isArray(obj.paths)) {
      obj.paths.forEach((item) => {
        const p = normalizePath(item);
        if (p) out.push(p);
      });
    }
    if (typeof obj.patch === 'string') {
      out.push(...extractPatchPaths(obj.patch));
    }
    if (typeof obj.input === 'string') {
      out.push(...extractPatchPaths(obj.input));
    }
  } else if (typeof (call && call.input) === 'string') {
    out.push(...extractPatchPaths(call.input));
  }
  return Array.from(new Set(out));
}

function flattenToolCalls(turns) {
  const list = Array.isArray(turns) ? turns : [];
  const calls = [];
  list.forEach((turn) => {
    if (!turn) return;
    if (turn.kind === 'steps' && Array.isArray(turn.calls)) {
      turn.calls.forEach((c) => { if (c) calls.push(c); });
    } else if (turn.kind === 'tool') {
      calls.push(turn);
    }
  });
  return calls;
}

/// Extract the latest substantive assistant text turn as the reviewable plan / summary.
export function extractPlanText(turns) {
  const list = Array.isArray(turns) ? turns : [];
  for (let i = list.length - 1; i >= 0; i -= 1) {
    const t = list[i];
    if (t && t.kind === 'text' && t.role === 'assistant' && typeof t.text === 'string' && t.text.trim()) {
      return t.text.trim();
    }
  }
  return '';
}

/// Group file-modifying tool calls by normalized relative path for collapsible review.
export function extractToolChanges(turns) {
  const byPath = new Map();
  flattenToolCalls(turns).forEach((call) => {
    const tool = String((call && call.name) || '').toLowerCase();
    if (!FILE_MODIFY_TOOLS.has(tool)) return;
    const paths = extractCallPaths(call);
    const summary = typeof call.output === 'string' && call.output.trim()
      ? call.output.trim().slice(0, 240)
      : '';
    paths.forEach((path) => {
      const prev = byPath.get(path) || {
        path,
        actions: [],
        count: 0,
        hasError: false,
        latestSummary: '',
      };
      const actions = prev.actions.includes(tool) ? prev.actions : prev.actions.concat(tool);
      byPath.set(path, {
        path,
        actions,
        count: prev.count + 1,
        hasError: prev.hasError || Boolean(call.isError),
        latestSummary: summary || prev.latestSummary,
      });
    });
  });
  return Array.from(byPath.values()).sort((a, b) => a.path.localeCompare(b.path));
}

/// Cleanly append a normalized workspace file path into composer text.
export function insertFilePathToken(currentInput, relPath) {
  const clean = normalizePath(relPath);
  if (!clean) return String(currentInput || '');
  const prev = String(currentInput || '');
  if (!prev) return `${clean} `;
  return /\s$/.test(prev) ? `${prev}${clean} ` : `${prev} ${clean} `;
}

/// Compute whether the footer「确认计划并清空上下文执行」action can arm right now.
export function planClearActionState({ sessionAgent, busy, liveSubagents, hasSession, canEdit }) {
  if (!canEdit) return { allowed: false, reason: '只读模式不可执行计划' };
  if (!hasSession) return { allowed: false, reason: '请先在对话中生成计划' };
  const verdict = clearGate({ busy: Boolean(busy || liveSubagents > 0), agent: sessionAgent });
  if (verdict === 'refuse-running') return { allowed: false, reason: '当前任务运行中，请等待结束后再清空上下文执行' };
  if (verdict === 'refuse-mode') return { allowed: false, reason: '仅 Plan 模式下可武装 /act_clear_context' };
  return { allowed: true, reason: '' };
}

export function workspaceFileEndpoint(nodeId, path) {
  const params = new URLSearchParams();
  if (nodeId) params.set('node_id', nodeId);
  params.set('path', path);
  return '/api/workspace/file?' + params.toString();
}

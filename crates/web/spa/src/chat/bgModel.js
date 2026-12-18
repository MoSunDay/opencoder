// chat/bgModel.js — /bg 后台 Shell 清单纯函数归一化、排序与输出分页拼接（无 React、无 class）。
import { formatRunDuration } from './sessionStatus.js';

export const BG_OUTPUT_PAGE_LIMIT = 200;

/// 归一化后台 Shell 状态到统一枚举：running | completed | failed | cancelled。
export function normalizeBgStatus(raw, okFlag = null, cancelledFlag = false) {
  if (cancelledFlag) return 'cancelled';
  const value = String(raw || '').toLowerCase();
  if (value === 'running' || value === 'active') return 'running';
  if (value === 'completed' || value === 'done' || value === 'ok') return 'completed';
  if (value === 'failed' || value === 'error') return 'failed';
  if (value === 'cancelled' || value === 'canceled') return 'cancelled';
  if (okFlag === true) return 'completed';
  if (okFlag === false) return 'failed';
  return 'running';
}

export function bgStatusColor(status) {
  const s = normalizeBgStatus(status);
  if (s === 'running') return 'processing';
  if (s === 'completed') return 'success';
  if (s === 'failed') return 'error';
  return 'default';
}

export function bgStatusLabel(status, exitCode = null) {
  const s = normalizeBgStatus(status);
  if (s === 'running') return '运行中';
  if (s === 'cancelled') return '已终止';
  if (s === 'completed') {
    return Number.isInteger(exitCode) ? `完成 (exit ${exitCode})` : '完成';
  }
  return Number.isInteger(exitCode) ? `失败 (exit ${exitCode})` : '失败';
}

export function formatOutputBytes(bytes) {
  const n = Number(bytes);
  if (!Number.isFinite(n) || n <= 0) return '0 B';
  if (n < 1024) return `${Math.floor(n)} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

/// 纯函数排序：运行中优先，其后按启动时间倒序（新启动在前），id 倒序打破平局。
export function sortBgShells(items) {
  const list = Array.isArray(items) ? items.slice() : [];
  list.sort((a, b) => {
    const aRun = a.status === 'running' ? 0 : 1;
    const bRun = b.status === 'running' ? 0 : 1;
    if (aRun !== bRun) return aRun - bRun;
    const aTs = Number.isFinite(a.startedAt) ? a.startedAt : 0;
    const bTs = Number.isFinite(b.startedAt) ? b.startedAt : 0;
    if (bTs !== aTs) return bTs - aTs;
    return String(b.id || '').localeCompare(String(a.id || ''));
  });
  return list;
}

function liveTurnId(turn) {
  return (turn && (turn.id || turn.bgId || turn.bg_id)) || null;
}

function recordId(rec) {
  return (rec && (rec.id || rec.bg_id || rec.bgId)) || null;
}

function buildRow(id, rec, live, nowMs) {
  const recStatus = rec ? normalizeBgStatus(rec.status) : null;
  const liveStatus = live
    ? normalizeBgStatus(live.status, live.ok ?? null, Boolean(live.cancelled))
    : null;
  // 若任一来源已进入终态，优先采用终态防止旧快照卡在 running。
  const status = (liveStatus && liveStatus !== 'running')
    ? liveStatus
    : ((recStatus && recStatus !== 'running') ? recStatus : (liveStatus || recStatus || 'running'));

  const startedAt = Number.isFinite(rec?.started_at)
    ? rec.started_at
    : (Number.isFinite(live?.startedAt) ? live.startedAt : 0);
  const completedAt = Number.isFinite(rec?.completed_at)
    ? rec.completed_at
    : (Number.isFinite(live?.completedAt) ? live.completedAt : null);
  const endTs = status === 'running' ? nowMs : (completedAt ?? startedAt);
  const durationMs = startedAt > 0 ? Math.max(0, endTs - startedAt) : 0;

  const exitCode = Number.isInteger(live?.exitCode)
    ? live.exitCode
    : (Number.isInteger(rec?.exit_code) ? rec.exit_code : null);
  const outputBytes = Number.isFinite(rec?.output_bytes) ? rec.output_bytes : 0;
  const command = String(rec?.command || live?.command || '').trim();
  const workdir = String(rec?.workdir || live?.workdir || '').trim();
  const summary = String(live?.summary || rec?.summary || '').trim();
  const pid = Number.isFinite(rec?.pid) ? rec.pid : (Number.isFinite(live?.pid) ? live.pid : 0);

  return {
    id,
    bgId: id,
    command,
    workdir,
    pid,
    status,
    exitCode,
    statusLabel: bgStatusLabel(status, exitCode),
    statusColor: bgStatusColor(status),
    outputBytes,
    bytesText: formatOutputBytes(outputBytes),
    startedAt,
    completedAt,
    durationMs,
    durationText: formatRunDuration(durationMs),
    summary,
  };
}

/// 合并 GET /api/sessions/:id/bg 持久化记录与 SSE 实时 bg_shell turns。
export function mergeBgShells(records, liveTurns, nowMs = Date.now()) {
  const liveById = new Map();
  if (Array.isArray(liveTurns)) {
    for (const turn of liveTurns) {
      if (turn && turn.kind === 'bg_shell') {
        const id = liveTurnId(turn);
        if (id) liveById.set(id, turn);
      }
    }
  }
  const seen = new Set();
  const rows = [];
  if (Array.isArray(records)) {
    for (const rec of records) {
      const id = recordId(rec);
      if (!id) continue;
      seen.add(id);
      rows.push(buildRow(id, rec, liveById.get(id) || null, nowMs));
    }
  }
  for (const [id, live] of liveById.entries()) {
    if (seen.has(id)) continue;
    rows.push(buildRow(id, null, live, nowMs));
  }
  return sortBgShells(rows);
}

/// 纯函数分页拼接：首屏/刷新直接替换，翻页（offset 递增）向后追加并更新 nextOffset。
export function mergeOutputPage(prevPage, payload) {
  const offset = Math.max(1, Number(payload?.offset) || 1);
  const limit = Math.max(1, Number(payload?.limit) || BG_OUTPUT_PAGE_LIMIT);
  const totalLines = Math.max(0, Number(payload?.total_lines) || 0);
  const chunk = typeof payload?.content === 'string' ? payload.content : '';
  const hasMore = Boolean(payload?.has_more);
  const status = normalizeBgStatus(payload?.status);
  const exitCode = Number.isInteger(payload?.exit_code) ? payload.exit_code : null;
  const append = Boolean(prevPage && offset > (prevPage.lastOffset || 0));
  const content = append
    ? [prevPage.content, chunk].filter((part) => part.length > 0).join('\n')
    : chunk;
  const loadedLines = content ? content.split('\n').length : 0;
  return {
    content,
    totalLines,
    startOffset: append ? (prevPage.startOffset || 1) : offset,
    lastOffset: offset,
    limit,
    loadedLines,
    nextOffset: offset + limit,
    hasMore,
    status,
    exitCode,
  };
}

/// 统计转录流中后台 Shell 总数与运行中数量（供状态栏与门控复用）。
export function bgShellCountsOf(turns) {
  const list = Array.isArray(turns) ? turns : [];
  let total = 0;
  let running = 0;
  for (const turn of list) {
    if (turn && turn.kind === 'bg_shell') {
      total += 1;
      if (normalizeBgStatus(turn.status, turn.ok ?? null, Boolean(turn.cancelled)) === 'running') {
        running += 1;
      }
    }
  }
  return { total, running };
}

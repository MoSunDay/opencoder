// chat/sessionStatus.js — TUI 对等会话状态条纯函数计算（无 React、无 class）。
//
// 口径对齐：
//   - crates/tui/src/fmt.rs::format_tokens_compact / format_run_duration
//   - crates/tui/src/theme.rs::context_meter（<=40 ok / <=80 warn / >80 error）
//   - crates/tui/src/render_status.rs::resolve_ctx_used（无本地估算兜底）
//   - crates/tui/src/model_session_switch.rs::pending_model_picks（FIFO 瞬态核销）

function positiveFinite(value) {
  return typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : null;
}

/// 从完整模型 ID（如 "provider/gpt-5"）提取简称（TUI model_bare 口径）。
export function shortModelName(model) {
  if (typeof model !== 'string') return '';
  const trimmed = model.trim();
  if (!trimmed) return '';
  const idx = trimmed.lastIndexOf('/');
  if (idx >= 0 && idx < trimmed.length - 1) {
    return trimmed.slice(idx + 1);
  }
  return trimmed;
}

/// 紧凑 token 格式化（对齐 crates/tui/src/fmt.rs::format_tokens_compact）。
export function formatTokensCompact(n) {
  if (typeof n !== 'number' || !Number.isFinite(n) || n < 0) return '0';
  const int = Math.floor(n);
  if (int < 1000) return String(int);
  const tiers = [
    [1_000_000_000_000, 't'],
    [1_000_000_000, 'b'],
    [1_000_000, 'm'],
    [1_000, 'k'],
  ];
  for (const [div, suffix] of tiers) {
    if (int >= div) {
      const text = (int / div).toFixed(2).replace(/\.?0+$/, '');
      return `${text}${suffix}`;
    }
  }
  return String(int);
}

/// 回合耗时秒级格式化（对齐 crates/tui/src/fmt.rs::format_run_duration）。
export function formatRunDuration(ms) {
  const safe = typeof ms === 'number' && Number.isFinite(ms) && ms > 0 ? ms : 0;
  const secs = Math.floor(safe / 1000);
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (h > 0) return `${h}h${m}m${s}s`;
  if (m > 0) return `${m}m${s}s`;
  return `${s}s`;
}

/// 计算上下文窗口使用健康度：
/// - 无真实 usage 时 used=null、pct=null、level='idle'（严禁本地估算，渲染「—」）。
/// - 有 usage 且已知窗口上限时按 TUI 阈值分档：<=40 ok / 41..=80 warning / >80 error（建议 /compact）。
/// - 有 usage 但缺窗口上限时展示真实累计 token，level='neutral'。
export function contextHealth(usage, fallbackLimit = null) {
  const u = usage && typeof usage === 'object' ? usage : null;
  const rawTotal = u
    ? (positiveFinite(u.total) ?? positiveFinite((positiveFinite(u.input) || 0) + (positiveFinite(u.output) || 0)))
    : null;
  const limit = (u && positiveFinite(u.contextWindow)) || positiveFinite(fallbackLimit);

  if (rawTotal === null) {
    return {
      used: null,
      limit,
      pct: null,
      level: 'idle',
      suggestCompact: false,
      usedText: '—',
      limitText: limit ? formatTokensCompact(limit) : null,
    };
  }

  if (!limit) {
    return {
      used: rawTotal,
      limit: null,
      pct: null,
      level: 'neutral',
      suggestCompact: false,
      usedText: formatTokensCompact(rawTotal),
      limitText: null,
    };
  }

  const pct = Math.min(100, Math.round((rawTotal / limit) * 100));
  const level = pct > 80 ? 'error' : (pct > 40 ? 'warning' : 'ok');
  return {
    used: rawTotal,
    limit,
    pct,
    level,
    suggestCompact: pct > 80,
    usedText: formatTokensCompact(rawTotal),
    limitText: formatTokensCompact(limit),
  };
}

/// 入队一条运行中排队切换模型的瞬态提示（不修改原数组）。
export function enqueuePendingModelPick(list, model) {
  const prev = Array.isArray(list) ? list : [];
  const clean = typeof model === 'string' ? model.trim() : '';
  if (!clean) return prev;
  return [...prev, { model: clean }];
}

/// 按 SSE `model_override_applied` / `model_switched` 帧核销瞬态排队选模提示，
/// 并返回本次已生效的新模型（若失败或非模型事件则为 null）。
export function reconcilePendingModelPick(list, frame) {
  const prev = Array.isArray(list) ? list : [];
  if (!frame || typeof frame !== 'object') {
    return { list: prev, appliedModel: null };
  }
  if (frame.event !== 'model_override_applied' && frame.event !== 'model_switched') {
    return { list: prev, appliedModel: null };
  }
  const data = frame.data && typeof frame.data === 'object' ? frame.data : {};
  const model = typeof data.model === 'string' && data.model.trim() ? data.model.trim() : null;
  const hasError = Boolean(data.error);

  let next = prev;
  if (prev.length > 0) {
    const idx = model ? prev.findIndex((item) => item.model === model) : 0;
    const dropIndex = idx >= 0 ? idx : 0;
    next = [...prev.slice(0, dropIndex), ...prev.slice(dropIndex + 1)];
  }
  return {
    list: next,
    appliedModel: !hasError && model ? model : null,
  };
}

/// TUI 10 格上下文进度条（对齐 crates/tui/src/theme.rs::context_meter：▰ / ▱）。
export function tuiContextMeter(pct) {
  const safe = typeof pct === 'number' && Number.isFinite(pct) ? Math.max(0, Math.min(100, pct)) : 0;
  const filled = Math.floor(safe / 10);
  return '▰'.repeat(filled) + '▱'.repeat(10 - filled);
}

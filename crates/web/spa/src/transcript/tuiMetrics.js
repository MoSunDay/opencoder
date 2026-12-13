// transcript/tuiMetrics.js — TUI info-corner metrics & formatters (纯函数，无 class).
// Mirrors:
//   - crates/tui/src/fmt.rs::format_tokens_cost_m
//   - crates/tui/src/session_ui/replay.rs (tokens_total across all rounds)
//   - crates/tui/src/theme.rs::rounded_block_line_tok ([tok cost] · [call cost] · [sub x/y])

function finiteNonNeg(v) {
  return typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : null;
}

/// Format session-lifetime token cost in millions matching TUI
/// `crates/tui/src/fmt.rs::format_tokens_cost_m`:
///   0 -> '0', else millions with 3 decimals floored at '0.001m'.
export function formatTokensCostM(total) {
  const n = finiteNonNeg(total);
  if (!n) return '0';
  const m = Math.max(0.001, n / 1_000_000);
  return `${m.toFixed(3)}m`;
}

/// Sum real token consumption across all persisted messages (including
/// pre-compaction history, mirroring TUI `replay.rs` lifetime `[tok cost]`)
/// and any subagent task records carrying usage. Never regresses below `floor`.
export function tokensTotalFromMessages(messages, subagents = null, floor = 0) {
  const list = Array.isArray(messages) ? messages : [];
  let sum = 0;
  for (let i = 0; i < list.length; i += 1) {
    const m = list[i];
    const u = m && m.usage;
    if (!u || typeof u !== 'object') continue;
    const rawTotal = finiteNonNeg(u.total_tokens);
    if (rawTotal !== null && rawTotal > 0) {
      sum += rawTotal;
    } else {
      const iTok = finiteNonNeg(u.input_tokens) || 0;
      const oTok = finiteNonNeg(u.output_tokens) || 0;
      sum += iTok + oTok;
    }
  }
  if (Array.isArray(subagents)) {
    for (let i = 0; i < subagents.length; i += 1) {
      const task = subagents[i];
      const tok = finiteNonNeg(task && (task.tokens_total ?? task.total_tokens ?? task.usage?.total_tokens));
      if (tok) sum += tok;
    }
  }
  const baseFloor = finiteNonNeg(floor) || 0;
  return Math.max(sum, baseFloor);
}

/// Count completed / total subagent turns in the current transcript for TUI
/// `[sub done/total]` corner badge.
export function countSubagents(turns) {
  const list = Array.isArray(turns) ? turns : [];
  let total = 0;
  let done = 0;
  for (let i = 0; i < list.length; i += 1) {
    const t = list[i];
    if (!t || t.kind !== 'subagent') continue;
    total += 1;
    if (t.status === 'done' || t.status === 'error' || t.status === 'cancelled') {
      done += 1;
    }
  }
  return { done, total };
}

/// Latest turn duration (ms) from persisted message timestamps: walks backwards
/// from the newest assistant message to its preceding real user prompt.
export function lastTurnDurationFromMessages(messages) {
  const list = Array.isArray(messages) ? messages : [];
  let lastAssistantTs = null;
  for (let i = list.length - 1; i >= 0; i -= 1) {
    const m = list[i];
    if (!m || typeof m !== 'object') continue;
    const ts = finiteNonNeg(m.created_at);
    if (lastAssistantTs === null) {
      if (m.role === 'assistant' && ts !== null && ts > 0) {
        lastAssistantTs = ts;
      }
      continue;
    }
    if (m.role === 'user' && !m.synthetic && ts !== null && ts > 0) {
      return Math.max(0, lastAssistantTs - ts);
    }
  }
  return 0;
}

// chat/modelNotice.js — pure mapping of the runner's APPLIED receipt frames
// (crates/session/src/runner/event.rs) to shell notice payloads (notice.js):
//   model_override_applied {mode, model, error?} — a queued /model pick
//     reached the turn boundary and was applied (runner model_switch.rs):
//     success → green `模型已生效: <model>`, refusal → red `模型应用失败`;
//   config_reload_applied {error?}            — the hot config reload
//     outcome: only a refusal is toasted (red `配置应用失败`); a clean
//     reload stays silent per spec (TUI config_reload_applied_only_marks_a_
//     refusal parity).
// Anything else (unrelated event, missing/garbage frame) → null: the caller
// (chat/useTranscriptStream.js onFrame) toasts only a non-null result. These
// receipts are live-only and never become transcript markers — reduce.js
// keeps its default arm, so the fold state is untouched.
// Pure function module: no state, no side effects, no class.

import { ok, err } from '../notice.js';

/// appliedNotice(frame) → { type, text } | null.
export function appliedNotice(frame) {
  if (!frame || typeof frame !== 'object') {
    return null;
  }
  const data = frame.data && typeof frame.data === 'object' ? frame.data : {};
  if (frame.event === 'model_override_applied') {
    return data.error ? err('模型应用失败: ' + data.error) : ok('模型已生效: ' + (data.model || ''));
  }
  if (frame.event === 'config_reload_applied') {
    return data.error ? err('配置应用失败: ' + data.error) : null;
  }
  return null;
}

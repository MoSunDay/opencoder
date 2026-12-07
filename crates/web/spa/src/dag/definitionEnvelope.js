// definitionEnvelope.js — pure helpers for the DAG definition save envelope.
// The memory estimate is envelope metadata NEXT TO `spec` (never a spec
// field): the server stores whatever the latest save declares and reads an
// omitted key as "clear". The editor therefore always sends the current
// declaration; the only way to drop it is an explicitly emptied field.

/// Bytes declared on a stored definition, or null when unset / malformed.
export function estimateOf(def) {
  const v = def && def.memory_estimate_bytes;
  return Number.isSafeInteger(v) && v >= 0 ? v : null;
}

/// Field text for the estimate input: the exact byte count, '' when unset.
export function estimateInputValue(def) {
  const bytes = estimateOf(def);
  return bytes === null ? '' : String(bytes);
}

/// Parse the estimate field: '' → { bytes: null } ("no constraint"); a
/// non-negative integer byte count → { bytes }; anything else → { error }.
export function parseEstimateInput(text) {
  const raw = String(text ?? '').trim();
  if (raw === '') {
    return { bytes: null };
  }
  if (!/^\d+$/.test(raw)) {
    return { error: '内存预估须为非负整数字节（留空 = 不约束）' };
  }
  const bytes = Number(raw);
  if (!Number.isSafeInteger(bytes)) {
    return { error: '内存预估超出可表示范围' };
  }
  return { bytes };
}

/// POST /api/dag/defs body: the estimate key travels only when declared, so
/// an emptied field is an explicit clear on the server.
export function saveEnvelope(spec, bytes) {
  return bytes === null || bytes === undefined ? { spec } : { spec, memory_estimate_bytes: bytes };
}

/// Human-readable size for hints ("512 B" / "1.5 KiB" / "1 GiB").
export function fmtBytes(bytes) {
  const n = Number(bytes);
  if (!Number.isFinite(n) || n < 0) {
    return '';
  }
  if (n < 1024) {
    return n + ' B';
  }
  const units = ['KiB', 'MiB', 'GiB', 'TiB'];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return (v >= 10 || Number.isInteger(v) ? v.toFixed(0) : v.toFixed(1)) + ' ' + units[i];
}

// transcript/toolSummary.js — TUI-parity function call input summarizer (纯函数，无 class).
// Mirrors crates/tui/src/chat_helpers.rs::summarize so the collapsed call row
// shows WHAT was executed (e.g. `bash ls -la`, `read crates/web/src/api.rs`),
// while clicking the row reveals ONLY the execution result.

const SUMMARY_KEYS = [
  'command',
  'cmd',
  'path',
  'file_path',
  'description',
  'pattern',
  'query',
  'url',
  'prompt',
  'question',
];

function singleLine(text) {
  return String(text || '').replace(/\s+/g, ' ').trim();
}

function parseMaybeJson(input) {
  if (input === null || input === undefined) return null;
  if (typeof input === 'object') return input;
  const raw = String(input).trim();
  if (!raw) return null;
  if ((raw.startsWith('{') && raw.endsWith('}')) || (raw.startsWith('[') && raw.endsWith(']'))) {
    try {
      return JSON.parse(raw);
    } catch {
      return raw;
    }
  }
  return raw;
}

/// Extract the concise single-line execution summary shown inline next to the
/// tool name in TUI function-call rows (`▸ bash cargo test`, `▸ read src/lib.rs`).
export function summarizeToolInput(input, toolName = '') {
  const parsed = parseMaybeJson(input);
  if (parsed === null || parsed === undefined) return '';
  if (typeof parsed === 'string') return singleLine(parsed);
  if (typeof parsed === 'object' && !Array.isArray(parsed)) {
    const keys = Object.keys(parsed);
    if (keys.length === 0) return '';
    // For search tools carrying both pattern and path, show both concisely.
    const lowerName = String(toolName || '').toLowerCase();
    if ((lowerName === 'grep' || lowerName === 'glob' || lowerName === 'search')
      && typeof parsed.pattern === 'string' && parsed.pattern.trim()) {
      const pat = singleLine(parsed.pattern);
      const loc = typeof parsed.path === 'string' && parsed.path.trim()
        ? singleLine(parsed.path)
        : '';
      return loc ? `${pat} (${loc})` : pat;
    }
    for (const key of SUMMARY_KEYS) {
      const val = parsed[key];
      if (typeof val === 'string' && val.trim()) {
        return singleLine(val);
      }
    }
    try {
      return singleLine(JSON.stringify(parsed));
    } catch {
      return '';
    }
  }
  try {
    return singleLine(JSON.stringify(parsed));
  } catch {
    return singleLine(parsed);
  }
}

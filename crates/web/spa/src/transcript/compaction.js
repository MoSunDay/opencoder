// transcript/compaction.js — pure text helpers for the 📝 Compaction block
// (TUI compaction_block.rs::render_collapsible parity). Plain JS on purpose:
// the header label is unit-tested without a DOM and shared by the transcript
// bubble (transcript.jsx) and the subagent compact lines (subagentBlock.jsx).

/// Line count mirroring Rust's `str::lines()`: a trailing newline does not
/// open an extra empty line (`"a\nb\n"` → 2, `""` → 0, `"\n"` → 1, `"a\n\n"`
/// → 2). CRLF pairs count as one break.
export function compactionLineCount(text) {
  const value = typeof text === 'string' ? text.replace(/\r\n/g, '\n') : '';
  if (value === '') {
    return 0;
  }
  const lines = value.split('\n');
  if (lines.length > 1 && lines[lines.length - 1] === '') {
    lines.pop();
  }
  return lines.length;
}

/// Header label: `📝 Compaction` while open; the `(N lines)` count of the
/// hidden body rides the label only while collapsed — the TUI's exact two
/// header shapes.
export function compactionHeader(text, open) {
  const base = '📝 Compaction';
  return open ? base : base + ' (' + compactionLineCount(text) + ' lines)';
}

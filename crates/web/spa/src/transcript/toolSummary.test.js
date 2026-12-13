import { describe, expect, it } from 'vitest';
import { summarizeToolInput } from './toolSummary.js';

describe('summarizeToolInput (TUI chat_helpers.rs::summarize parity)', () => {
  it('extracts primary execution target from JSON-stringified and raw object inputs', () => {
    expect(summarizeToolInput(JSON.stringify({ command: 'cargo test -p opencoder-web' }), 'bash'))
      .toBe('cargo test -p opencoder-web');
    expect(summarizeToolInput({ path: 'crates/web/src/api.rs', offset: 1 }, 'read'))
      .toBe('crates/web/src/api.rs');
    expect(summarizeToolInput(JSON.stringify({ file_path: 'src/chat.jsx', old_string: 'a', new_string: 'b' }), 'edit'))
      .toBe('src/chat.jsx');
    expect(summarizeToolInput({ pattern: 'contextHealth', path: 'crates/web/spa/src' }, 'grep'))
      .toBe('contextHealth (crates/web/spa/src)');
    expect(summarizeToolInput({ description: 'list files' }, 'custom'))
      .toBe('list files');
  });

  it('collapses multiline strings and handles empty or unknown objects cleanly', () => {
    expect(summarizeToolInput({ command: 'echo hi\n  echo bye' }, 'bash')).toBe('echo hi echo bye');
    expect(summarizeToolInput('{}', 'bash')).toBe('');
    expect(summarizeToolInput({ foo: 42 }, 'custom')).toBe('{"foo":42}');
    expect(summarizeToolInput('ls -la', 'bash')).toBe('ls -la');
    expect(summarizeToolInput(null, 'bash')).toBe('');
  });
});

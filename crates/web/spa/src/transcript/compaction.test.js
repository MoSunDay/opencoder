// transcript/compaction.test.js — pure header helpers for the 📝 Compaction
// block (TUI compaction_block.rs::render_collapsible parity): the collapsed
// header carries the `(N lines)` count of the hidden body, mirroring Rust's
// `str::lines()`; the expanded header drops the count.
import { describe, expect, it } from 'vitest';
import { compactionHeader, compactionLineCount } from './compaction.js';

describe('compactionLineCount (Rust str::lines())', () => {
  it('counts lines without a trailing-newline phantom', () => {
    expect(compactionLineCount('')).toBe(0);
    expect(compactionLineCount('one')).toBe(1);
    expect(compactionLineCount('a\nb')).toBe(2);
    expect(compactionLineCount('a\nb\n')).toBe(2);
    expect(compactionLineCount('\n')).toBe(1);
    expect(compactionLineCount('a\n\n')).toBe(2);
    expect(compactionLineCount('a\n\n\nb')).toBe(4);
  });

  it('CRLF pairs are one break; non-strings count as empty', () => {
    expect(compactionLineCount('a\r\nb\r\n')).toBe(2);
    expect(compactionLineCount('a\rb')).toBe(1);
    expect(compactionLineCount(null)).toBe(0);
    expect(compactionLineCount(undefined)).toBe(0);
    expect(compactionLineCount(7)).toBe(0);
  });
});

describe('compactionHeader', () => {
  it('collapsed: `📝 Compaction (N lines)`; expanded: `📝 Compaction`', () => {
    expect(compactionHeader('- a\n- b', false)).toBe('📝 Compaction (2 lines)');
    expect(compactionHeader('- a\n- b', true)).toBe('📝 Compaction');
    expect(compactionHeader('', false)).toBe('📝 Compaction (0 lines)');
    expect(compactionHeader('', true)).toBe('📝 Compaction');
  });
});

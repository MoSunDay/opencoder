// definitionEnvelope.test.js — pure-node suite for the save-envelope helpers:
// the estimate key is present only when declared, an emptied field parses to
// null (explicit clear), malformed text never becomes bytes, and the hint
// formatting stays lossless (the field itself always carries exact bytes).

import { describe, expect, it } from 'vitest';
import { estimateInputValue, estimateOf, fmtBytes, parseEstimateInput, saveEnvelope } from './definitionEnvelope.js';

const GIB = 2 ** 30;

describe('estimateOf / estimateInputValue', () => {
  it('reads the declared byte count and treats anything else as unset', () => {
    expect(estimateOf({ memory_estimate_bytes: 2 * GIB })).toBe(2 * GIB);
    expect(estimateOf({ memory_estimate_bytes: 0 })).toBe(0);
    for (const bad of [undefined, null, {}, { memory_estimate_bytes: null }, { memory_estimate_bytes: '2GiB' }, { memory_estimate_bytes: -1 }, { memory_estimate_bytes: 1.5 }]) {
      expect(estimateOf(bad)).toBeNull();
    }
  });

  it('renders the exact byte count as field text, empty when unset', () => {
    expect(estimateInputValue({ memory_estimate_bytes: 123456789 })).toBe('123456789');
    expect(estimateInputValue({})).toBe('');
    expect(estimateInputValue(null)).toBe('');
  });
});

describe('parseEstimateInput', () => {
  it('maps an emptied field to null (explicit clear) and integers to bytes', () => {
    expect(parseEstimateInput('')).toEqual({ bytes: null });
    expect(parseEstimateInput('   ')).toEqual({ bytes: null });
    expect(parseEstimateInput(' 512 ')).toEqual({ bytes: 512 });
    expect(parseEstimateInput('0')).toEqual({ bytes: 0 });
    expect(parseEstimateInput(String(2 * GIB))).toEqual({ bytes: 2 * GIB });
  });

  it('refuses unit suffixes, signs, decimals and out-of-range counts', () => {
    for (const bad of ['2GiB', '1 MiB', '-1', '+1', '1.5', '1e9', '0x10', 'abc', '99999999999999999999']) {
      const parsed = parseEstimateInput(bad);
      expect(parsed.bytes, bad).toBeUndefined();
      expect(parsed.error, bad).toBeTruthy();
    }
  });
});

describe('saveEnvelope', () => {
  it('carries the estimate key only when declared', () => {
    const spec = { name: 's', steps: [] };
    const bare = saveEnvelope(spec, null);
    expect(bare).toEqual({ spec });
    expect('memory_estimate_bytes' in bare).toBe(false);
    expect('memory_estimate_bytes' in saveEnvelope(spec, undefined)).toBe(false);
    expect(saveEnvelope(spec, 0)).toEqual({ spec, memory_estimate_bytes: 0 });
    expect(saveEnvelope(spec, 2 * GIB)).toEqual({ spec, memory_estimate_bytes: 2 * GIB });
  });
});

describe('fmtBytes', () => {
  it('formats exact and fractional IEC units, empty for invalid input', () => {
    expect(fmtBytes(0)).toBe('0 B');
    expect(fmtBytes(512)).toBe('512 B');
    expect(fmtBytes(1536)).toBe('1.5 KiB');
    expect(fmtBytes(2 * GIB)).toBe('2 GiB');
    expect(fmtBytes(1.5 * GIB)).toBe('1.5 GiB');
    expect(fmtBytes(123456789)).toBe('118 MiB');
    expect(fmtBytes(3 * 2 ** 40)).toBe('3 TiB');
    expect(fmtBytes(-1)).toBe('');
    expect(fmtBytes('x')).toBe('');
  });
});

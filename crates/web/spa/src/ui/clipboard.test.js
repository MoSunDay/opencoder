// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { copyText } from './clipboard.js';

const origClipboard = navigator.clipboard;
const origExec = document.execCommand;

afterEach(() => {
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: origClipboard });
  document.execCommand = origExec;
  vi.restoreAllMocks();
});

describe('copyText', () => {
  it('uses navigator.clipboard.writeText when available', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    expect(await copyText('hello world')).toBe(true);
    expect(writeText).toHaveBeenCalledWith('hello world');
  });

  it('falls back to execCommand("copy") on non-HTTPS LAN environments when clipboard API is absent or throws', async () => {
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: vi.fn().mockRejectedValue(new Error('NotAllowedError')) },
    });
    const execSpy = vi.fn(() => true);
    document.execCommand = execSpy;

    expect(await copyText('lan fallback text')).toBe(true);
    expect(execSpy).toHaveBeenCalledWith('copy');
    // Temporary textarea is cleaned up from DOM.
    expect(document.body.querySelectorAll('textarea')).toHaveLength(0);
  });

  it('returns false on empty text', async () => {
    expect(await copyText('')).toBe(false);
  });
});

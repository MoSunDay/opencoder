// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest';
import {
  clearMarkdownCache,
  decodeHtmlEntities,
  markdownCacheSize,
  markdownRows,
  markdownRowsUncached,
  rowText,
  sayPresentation,
} from './markdown.js';
const say = (text) => [{ kind: 'text', role: 'assistant', text }];
const texts = (rows) => rows.map(rowText);

describe('TUI Say preview and body use the same rendered lines', () => {
  it('renders heading and inline markup once, retaining styled body text', () => {
    const p = sayPresentation(say('# heading\n**body** and *detail*'));
    expect(p.preview).toBe('heading');
    expect(texts(p.rows)).toEqual(['', 'body and detail']);
    expect(p.rows.flat().find((part) => part.text === 'body').bold).toBe(true);
    expect(p.rows.flat().find((part) => part.text === 'detail').italic).toBe(true);
  });
  it('keeps streaming raw then switches to rendered preview without duplicates', () => {
    const parts = say('\n# heading\nbody');
    expect(sayPresentation(parts, true).preview).toBe('# heading');
    expect(texts(sayPresentation(parts, true).rows)).toEqual(['body']);
    expect(sayPresentation(parts).preview).toBe('heading');
    expect(sayPresentation(say('**single**')).rows).toEqual([]);
    expect(sayPresentation(say('\n\n  '))).toEqual({ preview: '', rows: [], other: [] });
  });
  it('retains code lines and closing fence when the opening label is the preview', () => {
    const p = sayPresentation(say('```rust\nfn main() {}\n\n// tail\n```'));
    expect(p.preview).toBe('┌ rust');
    expect(texts(p.rows)).toEqual(['│ fn main() {}', '│', '│ // tail', '└' + '─'.repeat(19)]);
  });
  it('preserves list numbering, nested items, entities, links and inline code', () => {
    const p = sayPresentation(say('1. **first** &amp; one\n2. `second`\n   - [child](https://example.com)'));
    expect(p.preview).toBe('1. first & one');
    expect(texts(p.rows)).toEqual(['2. `second`', '  • [child]']);
    expect(texts(markdownRows('> quote\n\n---'))).toEqual(['▎ quote', '', '─'.repeat(19)]);
  });
  it('never treats an image marker as Say text or executes authored HTML', () => {
    const image = { kind: 'text', role: 'assistant', text: '[image]', image: true };
    expect(sayPresentation([image])).toEqual({ preview: '', rows: [], other: [image] });
    expect(texts(markdownRows('<script>alert(1)</script>\n\n**safe**'))).toEqual(['safe']);
    expect(document.querySelector('script')).toBeNull();
  });
  it('retains readable Session text when the Markdown parser lacks browser APIs', () => {
    clearMarkdownCache();
    const at = Object.getOwnPropertyDescriptor(Array.prototype, 'at');
    Object.defineProperty(Array.prototype, 'at', { configurable: true, value: undefined });
    try {
      const p = sayPresentation(say('# 会话记录\n**执行细节**\n<script>alert(1)</script>'));
      expect(p.preview).toContain('会话记录');
      expect(texts(p.rows).join('\n')).toContain('执行细节');
      expect(document.querySelector('script')).toBeNull();
    } finally { Object.defineProperty(Array.prototype, 'at', at); }
  });
});

describe('zero-DOM HTML entity decoder and bounded LRU cache (10-2)', () => {
  it('decodes named, decimal, hex, and edge-case entities without touching DOM', () => {
    const createSpy = vi.spyOn(document, 'createElement');
    expect(decodeHtmlEntities('plain text')).toBe('plain text');
    expect(decodeHtmlEntities('&amp; &lt;tag&gt; &quot;hi&quot; &#39;ok&#39; &nbsp;')).toBe('& <tag> "hi" \'ok\' \u00a0');
    expect(decodeHtmlEntities('&#x1F680; &#65; &mdash; &hellip; &unknown;')).toBe('🚀 A — … &unknown;');
    expect(decodeHtmlEntities('&#0; &#xD800; &#x110000;')).toBe('\ufffd \ufffd \ufffd');
    expect(texts(markdownRows('**a &amp; b** `x &lt; y` &mdash; &#x2713;'))).toEqual(['a & b `x < y` — ✓']);
    expect(createSpy).not.toHaveBeenCalled();
    createSpy.mockRestore();
  });

  it('bounds LRU cache at 256 entries and skips oversized (>64KB) payloads', () => {
    clearMarkdownCache();
    for (let i = 0; i < 300; i += 1) {
      const src = `## Item ${i}\n\n**bold ${i}** &amp; \`code_${i}\``;
      expect(markdownRows(src)).toEqual(markdownRowsUncached(src));
    }
    expect(markdownCacheSize()).toBe(256);
    const huge = 'x '.repeat(40000);
    expect(markdownRows(huge)).toEqual(markdownRowsUncached(huge));
    expect(markdownCacheSize()).toBe(256);
  });
});

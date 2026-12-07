import { describe, expect, it } from 'vitest';
import { imageFingerprint, imageUrlOf, safeImageSrc } from './imageSrc.js';

const PNG = 'data:image/png;base64,iVBORw0KGgo=';

describe('safeImageSrc', () => {
  it('accepts raster data URIs and http(s) URLs', () => {
    expect(safeImageSrc(PNG)).toBe(PNG);
    expect(safeImageSrc('data:image/jpeg;base64,/9j/AA==')).toBe('data:image/jpeg;base64,/9j/AA==');
    expect(safeImageSrc('https://example.com/a.png')).toBe('https://example.com/a.png');
    expect(safeImageSrc('http://example.com/a')).toBe('http://example.com/a');
  });

  it('rejects script, file, svg and malformed sources', () => {
    expect(safeImageSrc('javascript:alert(1)')).toBeNull();
    expect(safeImageSrc('file:///tmp/a.png')).toBeNull();
    expect(safeImageSrc('data:image/svg+xml;base64,PHN2Zz4=')).toBeNull();
    expect(safeImageSrc('data:image/png;base64,')).toBeNull();
    expect(safeImageSrc('https://a b/x.png')).toBeNull();
    expect(safeImageSrc('https://a\nb')).toBeNull();
    expect(safeImageSrc(`https://example.com/${'a'.repeat(4096)}`)).toBeNull();
    expect(safeImageSrc('')).toBeNull();
    expect(safeImageSrc(null)).toBeNull();
    expect(safeImageSrc(42)).toBeNull();
  });
});

describe('imageUrlOf', () => {
  it('reads the flat, nested-object and nested-string shapes', () => {
    expect(imageUrlOf({ kind: 'image', url: PNG })).toBe(PNG);
    expect(imageUrlOf({ kind: 'image_url', image_url: { url: PNG } })).toBe(PNG);
    expect(imageUrlOf({ kind: 'image_url', image_url: PNG })).toBe(PNG);
  });

  it('returns null for missing or unsafe urls', () => {
    expect(imageUrlOf({ kind: 'text', text: 'x' })).toBeNull();
    expect(imageUrlOf({ url: 'javascript:alert(1)' })).toBeNull();
    expect(imageUrlOf(null)).toBeNull();
  });
});

describe('imageFingerprint', () => {
  it('is empty for no images and differs per payload without embedding it', () => {
    expect(imageFingerprint([])).toBe('');
    expect(imageFingerprint(undefined)).toBe('');
    const big = 'data:image/png;base64,' + 'A'.repeat(5000);
    const a = imageFingerprint([big]);
    const b = imageFingerprint([big + 'B']);
    expect(a).not.toBe(b);
    expect(a.length).toBeLessThan(200);
    expect(a).toContain('5022');
    expect(a).not.toContain('A'.repeat(100));
  });
});

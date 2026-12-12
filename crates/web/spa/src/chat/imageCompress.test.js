import { describe, expect, it, vi } from 'vitest';
import {
  COMPRESS_TARGET_BYTES,
  MAX_IMAGE_EDGE_PX,
  SERVER_IMAGE_LIMIT_BYTES,
  compressImageFile,
  computeTargetDimensions,
  formatBytes,
  formatCompressionNotice,
  shouldAttemptCompression,
} from './imageCompress.js';
import { fileToAttachment } from './attachments.js';

function fakeFile(name, type, size) {
  return { name, type, size };
}

describe('imageCompress pure helpers', () => {
  it('scales dimensions proportionally only when exceeding maxEdge', () => {
    expect(computeTargetDimensions(1920, 1080, 2560)).toEqual({ width: 1920, height: 1080 });
    expect(computeTargetDimensions(4000, 2000, 2560)).toEqual({ width: 2560, height: 1280 });
    expect(computeTargetDimensions(1500, 3000, 1500)).toEqual({ width: 750, height: 1500 });
  });

  it('formats sizes and compression notice clearly', () => {
    expect(formatBytes(8.4 * 1024 * 1024)).toBe('8.4 MiB');
    expect(formatBytes(512 * 1024)).toBe('512 KiB');
    expect(formatCompressionNotice(8.4 * 1024 * 1024, 1.1 * 1024 * 1024)).toBe('已自动压缩 8.4 MiB → 1.1 MiB');
  });

  it('triggers compression only on non-GIF oversized size or dimensions', () => {
    expect(shouldAttemptCompression({ size: 500_000, width: 1200, height: 800, type: 'image/jpeg' })).toBe(false);
    expect(shouldAttemptCompression({ size: 5 * 1024 * 1024, width: 1200, height: 800, type: 'image/jpeg' })).toBe(true);
    expect(shouldAttemptCompression({ size: 500_000, width: 4032, height: 3024, type: 'image/png' })).toBe(true);
    expect(shouldAttemptCompression({ size: 6 * 1024 * 1024, width: 1200, height: 800, type: 'image/gif' })).toBe(false);
  });
});

describe('compressImageFile', () => {
  it('passes small images through zero-loss without calling encoder', async () => {
    const input = fakeFile('small.png', 'image/png', 200 * 1024);
    const cleanup = vi.fn();
    const encode = vi.fn();
    const res = await compressImageFile(input, {
      decode: async () => ({ source: {}, width: 800, height: 600, cleanup }),
      encode,
    });
    expect(res.compressed).toBe(false);
    expect(res.file).toBe(input);
    expect(res.notice).toBe('');
    expect(encode).not.toHaveBeenCalled();
    expect(cleanup).toHaveBeenCalledOnce();
  });

  it('adaptively scales and steps down quality for an 8.4 MiB photo until <= 3.5 MiB', async () => {
    const input = fakeFile('IMG_001.JPG', 'image/jpeg', Math.round(8.4 * 1024 * 1024));
    const cleanup = vi.fn();
    let attempt = 0;
    const encode = vi.fn(async (_src, w, h, mime, quality) => {
      attempt += 1;
      expect(Math.max(w, h)).toBeLessThanOrEqual(MAX_IMAGE_EDGE_PX);
      // First two quality steps stay above 3.5 MiB; third lands at 1.1 MiB.
      const size = attempt < 3 ? Math.round(4.1 * 1024 * 1024) : Math.round(1.1 * 1024 * 1024);
      const blob = new Blob([new Uint8Array(64)], { type: mime });
      Object.defineProperty(blob, 'size', { value: size });
      return blob;
    });

    const res = await compressImageFile(input, {
      decode: async () => ({ source: {}, width: 4032, height: 3024, cleanup }),
      encode,
    });
    expect(res.compressed).toBe(true);
    expect(res.finalSize).toBeLessThanOrEqual(COMPRESS_TARGET_BYTES);
    expect(res.notice).toBe('已自动压缩 8.4 MiB → 1.1 MiB');
    expect(cleanup).toHaveBeenCalledOnce();
  });

  it('rejects oversized images when compression cannot get under 4 MiB or browser cannot decode', async () => {
    const input = fakeFile('huge.png', 'image/png', 9 * 1024 * 1024);
    await expect(compressImageFile(input, {
      decode: async () => ({ source: {}, width: 4000, height: 3000, cleanup: vi.fn() }),
      encode: async (_s, _w, _h, mime) => {
        const blob = new Blob([new Uint8Array(16)], { type: mime });
        Object.defineProperty(blob, 'size', { value: SERVER_IMAGE_LIMIT_BYTES + 100 });
        return blob;
      },
    })).rejects.toThrow(/超过单张 4 MiB 上限/);

    await expect(compressImageFile(input, {
      decode: async () => null,
    })).rejects.toThrow(/超过单张 4 MiB 上限/);
  });

  it('keeps GIF untouched and enforces strict MIME + 4 MiB rejection in fileToAttachment', async () => {
    const badMime = fakeFile('a.svg', 'image/svg+xml', 100);
    await expect(fileToAttachment(badMime)).rejects.toThrow(/不支持的图片类型/);

    const hugeGif = fakeFile('anim.gif', 'image/gif', 5 * 1024 * 1024);
    await expect(fileToAttachment(hugeGif)).rejects.toThrow(/超过单张 4 MiB 上限/);
  });
});

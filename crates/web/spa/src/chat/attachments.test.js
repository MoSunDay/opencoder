import { describe, expect, it } from 'vitest';
import {
  MAX_IMAGE_BYTES,
  MAX_IMAGES,
  attachmentDataUrls,
  attachmentFromText,
  describeSendError,
  validateImageFile,
} from './attachments.js';

const file = (name, type, size) => ({ name, type, size });
const PNG_URI = 'data:image/png;base64,iVBORw0KGgo=';

describe('validateImageFile', () => {
  it('accepts the raster types within the size limit', () => {
    for (const type of ['image/png', 'image/jpeg', 'image/jpg', 'image/webp', 'image/gif']) {
      expect(validateImageFile(file(`a.${type}`, type, 1024))).toBeNull();
    }
  });

  it('rejects other types, empty files and oversized images', () => {
    expect(validateImageFile(file('a.svg', 'image/svg+xml', 10))).toContain('不支持的图片类型');
    expect(validateImageFile(file('a.txt', 'text/plain', 10))).toContain('不支持的图片类型');
    expect(validateImageFile(file('a.png', 'image/png', 0))).toContain('空文件');
    expect(validateImageFile(file('a.png', 'image/png', MAX_IMAGE_BYTES + 1))).toContain('上限');
    expect(validateImageFile(null)).toContain('缺少图片文件');
  });
});

describe('attachmentFromText', () => {
  it('accepts data URIs and http(s) URLs with a raster extension', () => {
    const data = attachmentFromText(PNG_URI);
    expect(data.dataUrl).toBe(PNG_URI);
    expect(data.name).toBe('pasted-image.png');
    const url = attachmentFromText('https://example.com/dir/a.jpeg?x=1#y');
    expect(url.dataUrl).toBe('https://example.com/dir/a.jpeg?x=1#y');
    expect(url.name).toBe('a.jpeg');
  });

  it('returns null for plain text, non-image URLs and unsafe references', () => {
    expect(attachmentFromText('hello')).toBeNull();
    expect(attachmentFromText('')).toBeNull();
    expect(attachmentFromText('/tmp/a.png')).toBeNull();
    expect(attachmentFromText('file:///tmp/a.png')).toBeNull();
    expect(attachmentFromText('javascript:alert(1)')).toBeNull();
    expect(attachmentFromText('https://example.com/a.txt')).toBeNull();
    expect(attachmentFromText('https://example.com/a.png b')).toBeNull();
    expect(attachmentFromText(`https://example.com/${'a'.repeat(4096)}.png`)).toBeNull();
  });
});

describe('attachmentDataUrls + describeSendError', () => {
  it('keeps order and tolerates non-lists', () => {
    expect(attachmentDataUrls([{ dataUrl: 'a' }, { dataUrl: 'b' }])).toEqual(['a', 'b']);
    expect(attachmentDataUrls(null)).toEqual([]);
  });

  it('maps the body-limit failure to an attachment hint', () => {
    expect(describeSendError({ status: 413 })).toContain('4 MiB');
    expect(describeSendError({ status: 413 })).toContain(`${MAX_IMAGES} 张`);
    expect(describeSendError(new Error('boom'))).toBe('发送失败: boom');
    expect(describeSendError(null)).toBe('发送失败: 未知错误');
  });
});

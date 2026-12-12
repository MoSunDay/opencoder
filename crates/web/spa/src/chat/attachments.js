// Chat image attachments: client-side validation, file reading and paste
// recognition. Mirrors the server rules (api_images.rs): raster types only,
// 4 MiB per image, 6 images per turn. URLs are forwarded verbatim and never
// fetched by the browser.

import { compressImageFile } from './imageCompress.js';

export const MAX_IMAGES = 6;
export const MAX_IMAGE_BYTES = 4 * 1024 * 1024;
export const IMAGE_ACCEPT = 'image/png,image/jpeg,image/webp,image/gif';

const TYPE_BY_EXT = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  webp: 'image/webp',
  gif: 'image/gif',
};
const EXT_BY_TYPE = {
  'image/png': 'png',
  'image/jpeg': 'jpg',
  'image/jpg': 'jpg',
  'image/webp': 'webp',
  'image/gif': 'gif',
};
const DATA_URI = /^data:image\/(?:png|jpeg|jpg|webp|gif);base64,[A-Za-z0-9+/]+={0,2}$/;
const IMAGE_URL = /^https?:\/\/\S+$/i;
const URL_MAX_CHARS = 4096;

let sequence = 0;
const nextId = () => `att-${Date.now().toString(36)}-${(sequence += 1).toString(36)}`;

/// Returns an error message when `file` cannot be attached, else null.
export function validateImageFile(file) {
  if (!file) return '缺少图片文件';
  const type = String(file.type || '').toLowerCase();
  if (!EXT_BY_TYPE[type]) return `不支持的图片类型：${type || '未知'}（支持 PNG / JPEG / WebP / GIF）`;
  if (!(file.size > 0)) return `图片 ${file.name || ''} 是空文件`;
  if (file.size > MAX_IMAGE_BYTES) {
    return `图片 ${file.name || ''} 超过单张 ${MAX_IMAGE_BYTES / 1024 / 1024} MiB 上限`;
  }
  return null;
}

/// Read a File/Blob as a data URI (FileReader, so no fetch of local paths).
export function fileToDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(new Error(`读取图片失败：${file.name || ''}`));
    reader.readAsDataURL(file);
  });
}

function validateImageTypeAndSizeNonEmpty(file) {
  if (!file) return '缺少图片文件';
  const type = String(file.type || '').toLowerCase();
  if (!EXT_BY_TYPE[type]) return `不支持的图片类型：${type || '未知'}（支持 PNG / JPEG / WebP / GIF）`;
  if (!(file.size > 0)) return `图片 ${file.name || ''} 是空文件`;
  return null;
}

/// Validate + adaptively compress oversized raster files + read into an attachment record.
export async function fileToAttachment(file, compressOpts) {
  const preErr = validateImageTypeAndSizeNonEmpty(file);
  if (preErr) throw new Error(preErr);
  const compressed = await compressImageFile(file, compressOpts);
  const readyFile = compressed.file;
  const error = validateImageFile(readyFile);
  if (error) throw new Error(error);
  const dataUrl = await fileToDataUrl(readyFile);
  return {
    id: nextId(),
    dataUrl,
    name: readyFile.name || `pasted-image.${EXT_BY_TYPE[String(readyFile.type || '').toLowerCase()] || 'png'}`,
    size: readyFile.size,
    compressed: compressed.compressed,
    originalSize: compressed.originalSize,
    compressionNotice: compressed.notice,
  };
}

/// Recognize a pasted data URI or http(s) image URL. Returns an attachment
/// or null when the text is not an image reference (the composer then keeps
/// it as plain text).
export function attachmentFromText(text) {
  const value = typeof text === 'string' ? text.trim() : '';
  if (!value) return null;
  if (DATA_URI.test(value)) {
    const mime = value.slice(5, value.indexOf(';'));
    return {
      id: nextId(),
      dataUrl: value,
      name: `pasted-image.${EXT_BY_TYPE[mime] || 'png'}`,
      size: 0,
    };
  }
  if (!IMAGE_URL.test(value) || value.length > URL_MAX_CHARS || /[\s\u0000-\u001f\u007f]/.test(value)) {
    return null;
  }
  let pathname = '';
  try {
    pathname = new URL(value).pathname;
  } catch {
    return null;
  }
  const ext = pathname.toLowerCase().match(/\.([a-z0-9]+)$/)?.[1];
  if (!TYPE_BY_EXT[ext]) return null;
  const name = decodeURIComponent(pathname.split('/').pop() || '') || `linked-image.${ext}`;
  return { id: nextId(), dataUrl: value, name, size: 0 };
}

/// Wire payloads for the POST body: data URIs and http(s) URLs, in order.
export function attachmentDataUrls(list) {
  return (Array.isArray(list) ? list : []).map((item) => item.dataUrl);
}

/// Human-readable send failure, including the body-limit case.
export function describeSendError(e) {
  const status = e && e.status;
  const message = (e && e.message) || '';
  if (status === 413 || /413|payload too large|body limit/i.test(message)) {
    return `图片总大小超出服务端限制（单张最多 ${MAX_IMAGE_BYTES / 1024 / 1024} MiB，最多 ${MAX_IMAGES} 张）`;
  }
  return `发送失败: ${message || '未知错误'}`;
}

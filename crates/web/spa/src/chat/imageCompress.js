// chat/imageCompress.js — 客户端图片自适应压缩纯函数模块（无 class）。
//
// 仅当非 GIF 栅格图片超过安全体积阈值（3.2 MiB）或最长边超过 2560px 时，
// 通过 createImageBitmap + Canvas 按长边等比缩放并阶梯降低质量压缩至 ≤3.5 MiB，
// 确保满足服务端 api_images.rs 单张 4 MiB 与总帧 36 MiB 门禁；小图零损直通。

export const COMPRESS_TRIGGER_BYTES = Math.round(3.2 * 1024 * 1024);
export const COMPRESS_TARGET_BYTES = Math.round(3.5 * 1024 * 1024);
export const MAX_IMAGE_EDGE_PX = 2560;
export const SERVER_IMAGE_LIMIT_BYTES = 4 * 1024 * 1024;

const COMPRESSIBLE_TYPES = new Set(['image/png', 'image/jpeg', 'image/jpg', 'image/webp']);
const QUALITY_STEPS = [0.86, 0.76, 0.66, 0.54, 0.42];
const SCALE_STEPS = [1, 0.8, 0.65, 0.5];

export function isCompressibleType(type) {
  return COMPRESSIBLE_TYPES.has(String(type || '').toLowerCase());
}

export function formatBytes(bytes) {
  const n = Number(bytes) || 0;
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
  if (n >= 1024) return `${Math.round(n / 1024)} KiB`;
  return `${n} B`;
}

export function formatCompressionNotice(originalBytes, finalBytes) {
  return `已自动压缩 ${formatBytes(originalBytes)} → ${formatBytes(finalBytes)}`;
}

export function computeTargetDimensions(width, height, maxEdge = MAX_IMAGE_EDGE_PX) {
  const w = Math.max(1, Math.round(Number(width) || 1));
  const h = Math.max(1, Math.round(Number(height) || 1));
  const longest = Math.max(w, h);
  if (longest <= maxEdge) return { width: w, height: h };
  const ratio = maxEdge / longest;
  return {
    width: Math.max(1, Math.round(w * ratio)),
    height: Math.max(1, Math.round(h * ratio)),
  };
}

export function shouldAttemptCompression({ size = 0, width = 0, height = 0, type = '' }) {
  if (!isCompressibleType(type)) return false;
  return size > COMPRESS_TRIGGER_BYTES || Math.max(width || 0, height || 0) > MAX_IMAGE_EDGE_PX;
}

function replaceExtension(name, mime) {
  const ext = mime === 'image/webp' ? 'webp' : 'jpg';
  const base = String(name || 'image').replace(/\.[^.]+$/, '');
  return `${base}.${ext}`;
}

async function defaultDecode(file) {
  if (typeof globalThis.createImageBitmap === 'function') {
    const bitmap = await globalThis.createImageBitmap(file);
    return {
      source: bitmap,
      width: bitmap.width,
      height: bitmap.height,
      cleanup: () => bitmap.close?.(),
    };
  }
  return null;
}

async function defaultEncode(source, width, height, mime, quality) {
  if (typeof document === 'undefined') return null;
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext?.('2d');
  if (!ctx) return null;
  ctx.drawImage(source, 0, 0, width, height);
  return new Promise((resolve) => {
    if (typeof canvas.toBlob !== 'function') {
      resolve(null);
      return;
    }
    canvas.toBlob((blob) => resolve(blob || null), mime, quality);
  });
}

function blobToNamedFile(blob, name, mime) {
  const nextName = replaceExtension(name, mime);
  if (typeof File === 'function') {
    try {
      return new File([blob], nextName, { type: mime });
    } catch {
      // Fallback below for environments without File constructor support.
    }
  }
  return Object.assign(blob, { name: nextName, type: mime });
}

/// Adaptively compress oversized or ultra-high-resolution raster images on the client.
/// Small files and GIFs pass through zero-loss untouched.
export async function compressImageFile(file, opts = {}) {
  const originalSize = Number(file && file.size) || 0;
  const type = String((file && file.type) || '').toLowerCase();
  const passthrough = {
    file,
    compressed: false,
    originalSize,
    finalSize: originalSize,
    notice: '',
  };
  if (!file || !isCompressibleType(type)) return passthrough;

  const decode = opts.decode || defaultDecode;
  const encode = opts.encode || defaultEncode;
  const targetBytes = opts.targetBytes || COMPRESS_TARGET_BYTES;
  const maxEdge = opts.maxEdge || MAX_IMAGE_EDGE_PX;

  let decoded = null;
  try {
    decoded = await decode(file);
  } catch {
    decoded = null;
  }

  if (!decoded) {
    // Small file in an environment without canvas/bitmap decode: pass through zero-loss.
    if (originalSize <= SERVER_IMAGE_LIMIT_BYTES) return passthrough;
    throw new Error(`图片 ${file.name || ''} 超过单张 4 MiB 上限且当前浏览器不支持自动压缩`);
  }

  try {
    if (!shouldAttemptCompression({ size: originalSize, width: decoded.width, height: decoded.height, type })) {
      return passthrough;
    }

    let bestBlob = null;
    let bestMime = 'image/jpeg';
    const mimeOrder = type === 'image/jpeg' || type === 'image/jpg'
      ? ['image/jpeg', 'image/webp']
      : ['image/webp', 'image/jpeg'];

    for (const scale of SCALE_STEPS) {
      const dims = computeTargetDimensions(decoded.width, decoded.height, Math.max(320, Math.round(maxEdge * scale)));
      for (const mime of mimeOrder) {
        for (const quality of QUALITY_STEPS) {
          const blob = await encode(decoded.source, dims.width, dims.height, mime, quality);
          if (!blob || !(blob.size > 0)) continue;
          if (!bestBlob || blob.size < bestBlob.size) {
            bestBlob = blob;
            bestMime = blob.type || mime;
          }
          if (blob.size <= targetBytes) {
            const outFile = blobToNamedFile(blob, file.name, bestMime);
            return {
              file: outFile,
              compressed: true,
              originalSize,
              finalSize: outFile.size,
              notice: formatCompressionNotice(originalSize, outFile.size),
            };
          }
        }
      }
    }

    if (bestBlob && bestBlob.size <= SERVER_IMAGE_LIMIT_BYTES) {
      const outFile = blobToNamedFile(bestBlob, file.name, bestMime);
      return {
        file: outFile,
        compressed: true,
        originalSize,
        finalSize: outFile.size,
        notice: formatCompressionNotice(originalSize, outFile.size),
      };
    }

    throw new Error(`图片 ${file.name || ''} 压缩后仍超过单张 4 MiB 上限，请裁剪后重试`);
  } finally {
    decoded.cleanup?.();
  }
}

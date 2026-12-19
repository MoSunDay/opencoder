// Image-source guards shared by the transcript renderer and the composer.
// Only raster data URIs and http(s) URLs may reach an <img src>; everything
// else (javascript:, file:, data:image/svg+xml) renders as the `[image]`
// fallback text. Mirrors the server-side allowlist in api_images.rs.

const SAFE_DATA_IMAGE = /^data:image\/(?:png|jpeg|jpg|webp|gif);base64,[A-Za-z0-9+/]+={0,2}$/;
const HTTP_IMAGE = /^https?:\/\/\S+$/i;
const URL_MAX_CHARS = 4096;

/// Returns the URL when it is safe to use as an image source, else null.
export function safeImageSrc(url) {
  if (typeof url !== 'string' || !url) return null;
  if (SAFE_DATA_IMAGE.test(url)) return url;
  if (!HTTP_IMAGE.test(url)) return null;
  if (url.length > URL_MAX_CHARS) return null;
  if (/[\s\u0000-\u001f\u007f]/.test(url)) return null;
  return url;
}

/// Normalized URL of a wire image block: `{url}`, `{image_url: {url}}` and
/// `{image_url: "..."}` are all accepted shapes (older fixtures use the
/// nested form). Returns null when no safe URL is present.
export function imageUrlOf(block) {
  if (!block || typeof block !== 'object') return null;
  if (typeof block.url === 'string') return safeImageSrc(block.url);
  const nested = block.image_url;
  if (typeof nested === 'string') return safeImageSrc(nested);
  if (nested && typeof nested === 'object' && typeof nested.url === 'string') {
    return safeImageSrc(nested.url);
  }
  return null;
}

/// Compact identity for a list of image strings (base64 payloads can be
/// several MiB): length + head/tail slices, so retry signatures and attempt
/// keys never copy the full payload through JSON.stringify.
export function imageFingerprint(images) {
  const list = Array.isArray(images) ? images : [];
  if (!list.length) return '';
  return list.map((image) => {
    const value = String(image == null ? '' : image);
    const head = value.slice(0, 32);
    const tail = value.length > 48 ? value.slice(-16) : '';
    return `${value.length}:${head}${tail}`;
  }).join('|');
}

/// Filter an array of candidate image strings (e.g. tool-returned images) to
/// only safe raster data URIs or http(s) URLs.
export function safeImagesOf(list) {
  if (!Array.isArray(list) || list.length === 0) return [];
  const out = [];
  for (let i = 0; i < list.length; i += 1) {
    const safe = safeImageSrc(list[i]);
    if (safe) out.push(safe);
  }
  return out;
}

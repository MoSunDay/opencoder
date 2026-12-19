//! Bytes -> data-URI helpers for tools that return images to the vision model.

use anyhow::{Context, Result};
use base64::Engine;

/// Rejection reasons when strictly validating raster image bytes for vision APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterImageError {
    /// Input appears to be SVG vector markup rather than a raster image.
    Svg,
    /// Input does not match a vision-API-supported raster format (PNG/JPEG/GIF/WebP).
    Unsupported,
}

/// Strictly detect a vision-API-supported raster image MIME type from magic
/// bytes (PNG, JPEG, GIF, or WebP). Returns `None` for SVG, BMP, plain text,
/// or corrupt/truncated headers. Matches `opencoder_core::image_input`.
pub fn detect_raster_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Heuristic check for SVG vector files (including XML-prolog or UTF-8 BOM
/// headers) so callers can return an actionable rasterization hint.
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let trimmed = trimmed
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &trimmed[i..])
        .unwrap_or(&[]);
    let head_len = trimmed.len().min(512);
    let head = String::from_utf8_lossy(&trimmed[..head_len]).to_ascii_lowercase();
    if starts_with_svg_tag(&head) {
        return true;
    }
    (head.starts_with("<?xml") || head.starts_with("<!doctype svg")) && head.contains("<svg")
}

fn starts_with_svg_tag(lower_head: &str) -> bool {
    match lower_head.strip_prefix("<svg") {
        Some(rest) => {
            rest.is_empty()
                || rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
        }
        None => false,
    }
}

/// Validate that `bytes` represent a supported raster image (PNG/JPEG/GIF/WebP)
/// and encode them into `(mime, data:<mime>;base64,<...>)`.
pub fn encode_raster_data_uri(bytes: &[u8]) -> Result<(&'static str, String), RasterImageError> {
    let mime = match detect_raster_mime(bytes) {
        Some(m) => m,
        None if looks_like_svg(bytes) => return Err(RasterImageError::Svg),
        None => return Err(RasterImageError::Unsupported),
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok((mime, format!("data:{mime};base64,{b64}")))
}

/// Best-effort pixel dimension extraction `(width, height)` from a raster image
/// header. Pure and bounds-checked: returns `None` if the header is minimal or
/// unrecognized rather than failing the image load.
pub fn parse_image_dimensions(bytes: &[u8], mime: &str) -> Option<(u32, u32)> {
    let dims = match mime {
        "image/png" => parse_png_dimensions(bytes),
        "image/gif" => parse_gif_dimensions(bytes),
        "image/webp" => parse_webp_dimensions(bytes),
        "image/jpeg" => parse_jpeg_dimensions(bytes),
        _ => None,
    }?;
    (dims.0 > 0 && dims.1 > 0).then_some(dims)
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((w, h))
}

fn parse_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 {
        return None;
    }
    let w = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
    let h = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
    Some((w, h))
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 16 {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" if bytes.len() >= 30 => {
            let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            Some((w, h))
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2F => {
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let w = 1 + (bits & 0x3FFF);
            let h = 1 + ((bits >> 14) & 0x3FFF);
            Some((w, h))
        }
        b"VP8 " if bytes.len() >= 30 && bytes[23..26] == [0x9D, 0x01, 0x2A] => {
            let w = (u16::from_le_bytes(bytes[26..28].try_into().ok()?) & 0x3FFF) as u32;
            let h = (u16::from_le_bytes(bytes[28..30].try_into().ok()?) & 0x3FFF) as u32;
            Some((w, h))
        }
        _ => None,
    }
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 1 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            return None;
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if seg_len < 7 || i + 7 > bytes.len() {
                return None;
            }
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return Some((w, h));
        }
        i += seg_len;
    }
    None
}

/// Sniff the image MIME type from magic bytes. Falls back to `image/png`
/// (a safe default most providers render) when the signature is unknown.
pub fn sniff_mime(bytes: &[u8]) -> &'static str {
    if let Some(mime) = detect_raster_mime(bytes) {
        mime
    } else if bytes.starts_with(b"BM") {
        "image/bmp"
    } else {
        "image/png"
    }
}

/// Encode raw image bytes into a `data:<mime>;base64,<...>` URI.
pub fn bytes_to_data_uri(bytes: &[u8]) -> String {
    let mime = sniff_mime(bytes);
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{b64}")
}

/// Read an image file and return its data URI. Errors if the file cannot be
/// read. Use for local image files and saved screenshots.
pub fn file_to_data_uri(path: &std::path::Path) -> Result<String> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("cannot read image file: {}", path.display()))?;
    Ok(bytes_to_data_uri(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Minimal PNG prefix (signature + IHDR tag).
    const PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR chunk
    ];

    // Minimal JPEG with SOI + marker.
    const JPEG_BYTES: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];

    const GIF_BYTES: &[u8] = b"GIF89a";
    const WEBP_BYTES: &[u8] = &[b'R', b'I', b'F', b'F', 0, 0, 0, 0, b'W', b'E', b'B', b'P'];
    const BMP_BYTES: &[u8] = b"BM";

    #[test]
    fn sniff_mime_recognizes_png() {
        assert_eq!(sniff_mime(PNG_BYTES), "image/png");
    }

    #[test]
    fn sniff_mime_recognizes_jpeg() {
        assert_eq!(sniff_mime(JPEG_BYTES), "image/jpeg");
    }

    #[test]
    fn sniff_mime_recognizes_gif() {
        assert_eq!(sniff_mime(GIF_BYTES), "image/gif");
    }

    #[test]
    fn sniff_mime_recognizes_webp() {
        assert_eq!(sniff_mime(WEBP_BYTES), "image/webp");
    }

    #[test]
    fn sniff_mime_recognizes_bmp() {
        assert_eq!(sniff_mime(BMP_BYTES), "image/bmp");
    }

    #[test]
    fn sniff_mime_defaults_unknown_to_png() {
        assert_eq!(sniff_mime(b"not an image at all"), "image/png");
        assert_eq!(sniff_mime(&[]), "image/png");
    }

    #[test]
    fn detect_raster_mime_accepts_four_vision_formats_and_rejects_others() {
        assert_eq!(detect_raster_mime(PNG_BYTES), Some("image/png"));
        assert_eq!(detect_raster_mime(JPEG_BYTES), Some("image/jpeg"));
        assert_eq!(detect_raster_mime(GIF_BYTES), Some("image/gif"));
        assert_eq!(detect_raster_mime(WEBP_BYTES), Some("image/webp"));
        assert_eq!(detect_raster_mime(BMP_BYTES), None);
        assert_eq!(detect_raster_mime(b"<svg></svg>"), None);
        assert_eq!(detect_raster_mime(b"plain text"), None);
        assert_eq!(detect_raster_mime(&[]), None);
    }

    #[test]
    fn encode_raster_data_uri_distinguishes_svg_from_generic_unsupported() {
        assert_eq!(
            encode_raster_data_uri(b"  <svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Err(RasterImageError::Svg)
        );
        assert_eq!(
            encode_raster_data_uri(b"\xEF\xBB\xBF<?xml version=\"1.0\"?><SVG/>"),
            Err(RasterImageError::Svg)
        );
        assert_eq!(
            encode_raster_data_uri(BMP_BYTES),
            Err(RasterImageError::Unsupported)
        );
        assert_eq!(
            encode_raster_data_uri(b"<html><body>hi</body></html>"),
            Err(RasterImageError::Unsupported)
        );
        let (mime, uri) = encode_raster_data_uri(PNG_BYTES).expect("png accepted");
        assert_eq!(mime, "image/png");
        assert!(uri.starts_with("data:image/png;base64,"));
    }

    #[test]
    fn parse_image_dimensions_reads_png_gif_jpeg_webp_and_handles_short_headers() {
        // Minimal 16-byte PNG has no width/height fields -> None safely.
        assert_eq!(parse_image_dimensions(PNG_BYTES, "image/png"), None);

        // Full 24-byte PNG IHDR: 640x480.
        let mut png = PNG_BYTES.to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(parse_image_dimensions(&png, "image/png"), Some((640, 480)));

        // GIF89a header: 320x200.
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&200u16.to_le_bytes());
        assert_eq!(parse_image_dimensions(&gif, "image/gif"), Some((320, 200)));

        // JPEG SOI + APP0 (len 4) + SOF0 (len 11, precision 8, h=240, w=320).
        let jpeg: Vec<u8> = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00,
            0xF0, 0x01, 0x40, 0x01, 0x01, 0x11, 0x00,
        ];
        assert_eq!(
            parse_image_dimensions(&jpeg, "image/jpeg"),
            Some((320, 240))
        );

        // WebP VP8X: 800x600 (stored as w-1=799, h-1=599 in 24-bit LE).
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0".to_vec();
        webp.extend_from_slice(&799u32.to_le_bytes()[..3]);
        webp.extend_from_slice(&599u32.to_le_bytes()[..3]);
        assert_eq!(
            parse_image_dimensions(&webp, "image/webp"),
            Some((800, 600))
        );
    }

    #[test]
    fn bytes_to_data_uri_produces_png_uri() {
        let uri = bytes_to_data_uri(PNG_BYTES);
        assert!(
            uri.starts_with("data:image/png;base64,"),
            "expected png data uri, got: {uri}"
        );
        let b64 = &uri["data:image/png;base64,".len()..];
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .expect("data uri body must be base64");
        assert_eq!(decoded, PNG_BYTES);
    }

    #[test]
    fn bytes_to_data_uri_produces_jpeg_uri() {
        let uri = bytes_to_data_uri(JPEG_BYTES);
        assert!(
            uri.starts_with("data:image/jpeg;base64,"),
            "expected jpeg data uri, got: {uri}"
        );
    }
}

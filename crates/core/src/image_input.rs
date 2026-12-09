//! Image attachment validation shared by the control plane, web API, and tools.
//!
//! Only `data:image/<fmt>;base64,...` raster data URIs (png/jpeg/webp/gif) and
//! `http(s)://` URLs are accepted. Bare local paths, `file://`, `javascript:`,
//! SVG, oversized payloads, and mismatched magic bytes are rejected before any
//! execution or session row is persisted.

use base64::Engine as _;
use serde_json::Value;

/// Maximum number of images accepted on one prompt.
pub const MAX_IMAGES: usize = 6;
/// Maximum decoded size of a single image, in bytes (4 MiB).
pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum length of an `http(s)` image URL, in characters.
pub const MAX_URL_CHARS: usize = 4096;
/// Route body limit: `MAX_IMAGES * MAX_IMAGE_BYTES` base64 (~32 MiB) plus
/// JSON overhead. Shared with the fleet protocol and nginx sample.
pub const IMAGE_BODY_LIMIT: usize = crate::fleet::MAX_IMAGE_BODY_BYTES;

/// Validate the `images` field of a prompt/create/steer body. Every entry
/// must be an allowed `data:image/...;base64,...` URI or an `http(s)` URL.
pub fn validate_images(images: &[String]) -> Result<(), String> {
    validate_images_with_limit(images, MAX_IMAGES, MAX_IMAGE_BYTES)
}

/// Validate an optional JSON `images` field before persisting or dispatching.
/// Missing or `null` means no attachments; any other non-array or non-string
/// item is rejected.
pub fn validate_images_json(value: Option<&Value>) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.is_null() {
        return Ok(());
    }
    let Some(items) = value.as_array() else {
        return Err("images must be an array of strings".into());
    };
    let mut strings = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let Some(entry) = item.as_str() else {
            return Err(format!("images[{idx}]: expected a string"));
        };
        strings.push(entry.to_owned());
    }
    validate_images(&strings)
}

fn validate_images_with_limit(
    images: &[String],
    max_images: usize,
    max_bytes: usize,
) -> Result<(), String> {
    if images.len() > max_images {
        return Err(format!(
            "too many images: {} exceeds the maximum of {max_images}",
            images.len()
        ));
    }
    for (idx, image) in images.iter().enumerate() {
        validate_one(image, max_bytes).map_err(|e| format!("images[{idx}]: {e}"))?;
    }
    Ok(())
}

fn validate_one(image: &str, max_bytes: usize) -> Result<(), String> {
    if image.trim().is_empty() {
        return Err("image must not be empty".into());
    }
    if let Some(rest) = image.strip_prefix("data:") {
        return validate_data_uri(rest, max_bytes);
    }
    if image.starts_with("http://") || image.starts_with("https://") {
        return validate_url(image);
    }
    Err(
        "unsupported image source: expected a data:image/<fmt>;base64 URI or an http(s) URL;          local paths and file:// URLs are not accepted"
            .into(),
    )
}

fn validate_url(url: &str) -> Result<(), String> {
    if url.chars().count() > MAX_URL_CHARS {
        return Err(format!(
            "image URL exceeds the maximum of {MAX_URL_CHARS} characters"
        ));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("image URL must not contain control characters or whitespace".into());
    }
    Ok(())
}

fn validate_data_uri(rest: &str, max_bytes: usize) -> Result<(), String> {
    let (meta, payload) = rest.split_once(',').ok_or_else(|| {
        "malformed data URI: expected data:image/<fmt>;base64,<payload>".to_string()
    })?;
    let mime = meta
        .strip_suffix(";base64")
        .ok_or_else(|| "malformed data URI: only base64 payloads are accepted".to_string())?;
    if !matches!(
        mime,
        "image/png" | "image/jpeg" | "image/jpg" | "image/webp" | "image/gif"
    ) {
        return Err(format!(
            "unsupported image MIME type {mime:?}: expected png, jpeg, webp or gif"
        ));
    }
    if payload.is_empty() {
        return Err("image payload must not be empty".into());
    }
    // Reject obviously oversized base64 before allocating the decoded buffer.
    let max_encoded = max_bytes.div_ceil(3).saturating_mul(4);
    if payload.len() > max_encoded {
        return Err(format!(
            "image exceeds the maximum of {max_bytes} decoded bytes"
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|_| "image payload is not valid base64".to_string())?;
    if bytes.is_empty() {
        return Err("image payload must not be empty".into());
    }
    if bytes.len() > max_bytes {
        return Err(format!(
            "image exceeds the maximum of {max_bytes} decoded bytes (got {})",
            bytes.len()
        ));
    }
    let detected = detect_format(&bytes);
    match detected {
        Some(actual) if mime_matches(mime, actual) => Ok(()),
        Some(actual) => Err(format!(
            "image MIME type {mime:?} does not match the {actual} signature"
        )),
        None => Err("image payload does not match a known png/jpeg/webp/gif signature".into()),
    }
}

fn mime_matches(mime: &str, detected: &str) -> bool {
    matches!(
        (mime, detected),
        ("image/png", "png")
            | ("image/jpeg", "jpeg")
            | ("image/jpg", "jpeg")
            | ("image/webp", "webp")
            | ("image/gif", "gif")
    )
}

fn detect_format(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpeg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("gif");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0];
    const WEBP: &[u8] = b"RIFF\0\0\0\0WEBPVP8 ";
    const GIF: &[u8] = b"GIF89a\0\0";

    fn data_uri(mime: &str, bytes: &[u8]) -> String {
        let payload = base64::engine::general_purpose::STANDARD.encode(bytes);
        format!("data:{mime};base64,{payload}")
    }

    fn err_of(images: &[String]) -> String {
        validate_images(images).expect_err("must be rejected")
    }

    #[test]
    fn accepts_png_jpeg_webp_and_gif_data_uris() {
        for (mime, bytes) in [
            ("image/png", PNG),
            ("image/jpeg", JPEG),
            ("image/jpg", JPEG),
            ("image/webp", WEBP),
            ("image/gif", GIF),
        ] {
            validate_images(&[data_uri(mime, bytes)])
                .unwrap_or_else(|e| panic!("{mime} must be accepted: {e}"));
        }
    }

    #[test]
    fn accepts_http_and_https_urls_without_fetching() {
        for url in [
            "https://example.com/a.png",
            "http://example.com/a",
            "https://example.com/no-extension",
        ] {
            validate_images(&[url.to_string()])
                .unwrap_or_else(|e| panic!("{url} must be accepted: {e}"));
        }
    }

    #[test]
    fn rejects_mime_that_does_not_match_the_magic_number() {
        let e = err_of(&[data_uri("image/png", JPEG)]);
        assert!(e.contains("does not match"), "{e}");
        assert!(e.contains("jpeg"), "{e}");
    }

    #[test]
    fn rejects_invalid_base64_and_empty_payload() {
        let bad = "data:image/png;base64,not*base64*";
        assert!(err_of(&[bad.to_string()]).contains("not valid base64"));
        let empty = "data:image/png;base64,";
        assert!(err_of(&[empty.to_string()]).contains("must not be empty"));
    }

    #[test]
    fn rejects_oversized_images() {
        let uri = data_uri("image/png", &[0u8; 65]);
        let e = validate_images_with_limit(&[uri], 6, 64).expect_err("must be rejected");
        assert!(e.contains("exceeds the maximum"), "{e}");
    }

    #[test]
    fn rejects_more_than_the_limit() {
        let images: Vec<String> = (0..7).map(|_| data_uri("image/png", PNG)).collect();
        let e =
            validate_images_with_limit(&images, 6, MAX_IMAGE_BYTES).expect_err("must be rejected");
        assert!(e.contains("too many images"), "{e}");
    }

    #[test]
    fn rejects_bare_paths_and_file_urls() {
        for bad in ["/tmp/a.png", "C:\\tmp\\a.png", "file:///tmp/a.png", "a.png"] {
            let e = err_of(&[bad.to_string()]);
            assert!(e.contains("local paths"), "{bad}: {e}");
        }
    }

    #[test]
    fn rejects_javascript_and_svg_data_uris() {
        assert!(err_of(&["javascript:alert(1)".to_string()]).contains("unsupported image source"));
        let svg = "data:image/svg+xml;base64,PHN2Zy8+";
        assert!(err_of(&[svg.to_string()]).contains("unsupported image MIME type"));
        assert!(err_of(&[data_uri("image/png", b"<svg/>")]).contains("does not match a known"));
    }

    #[test]
    fn rejects_empty_entries_and_bad_urls() {
        assert!(err_of(&["".to_string()]).contains("must not be empty"));
        assert!(err_of(&["https://a b/x.png".to_string()]).contains("whitespace"));
        assert!(err_of(&["https://a\nb".to_string()]).contains("control characters"));
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_CHARS));
        assert!(err_of(&[long]).contains("exceeds the maximum of 4096"));
    }

    #[test]
    fn validate_images_json_accepts_absent_null_or_valid_array_and_rejects_bad_shapes() {
        assert!(validate_images_json(None).is_ok());
        assert!(validate_images_json(Some(&Value::Null)).is_ok());
        assert!(validate_images_json(Some(&json!([]))).is_ok());
        assert!(validate_images_json(Some(&json!([data_uri("image/png", PNG)]))).is_ok());
        assert!(validate_images_json(Some(&json!("not-an-array")))
            .unwrap_err()
            .contains("array"));
        assert!(validate_images_json(Some(&json!([123])))
            .unwrap_err()
            .contains("expected a string"));
        assert!(validate_images_json(Some(&json!(["file:///etc/passwd"])))
            .unwrap_err()
            .contains("local paths"));
    }
}

//! Shared HTTP response compression, content-encoding negotiation, and ETag
//! helpers for both `opencoder-web` and `opencoder-control`.

use std::io::Write;

use axum::body::Bytes;
use axum::http::{header, Response};
use flate2::{write::GzEncoder, Compression};
use http_body::Body;
use sha2::{Digest, Sha256};
use tower_http::compression::{CompressionLayer, CompressionLevel, Predicate};

/// Minimum exact body size (in bytes) eligible for on-the-fly compression.
const MIN_COMPRESS_BYTES: u64 = 256;

/// Negotiated encoding for pre-compressed embedded static assets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticEncoding {
    Brotli,
    Gzip,
    Identity,
}

impl StaticEncoding {
    pub fn header_value(self) -> Option<&'static str> {
        match self {
            Self::Brotli => Some("br"),
            Self::Gzip => Some("gzip"),
            Self::Identity => None,
        }
    }
}

/// Response predicate for `tower_http::compression::CompressionLayer`.
///
/// Explicitly skips SSE (`text/event-stream`), binary/already-compressed
/// content types, already-encoded responses (e.g. pre-compressed static assets
/// or passthrough release proxies), empty/304 statuses, and tiny bodies.
#[derive(Clone, Copy, Debug, Default)]
pub struct CompressibleResponse;

impl Predicate for CompressibleResponse {
    fn should_compress<B>(&self, response: &Response<B>) -> bool
    where
        B: Body,
    {
        let status = response.status();
        if status.is_informational()
            || status == axum::http::StatusCode::NO_CONTENT
            || status == axum::http::StatusCode::NOT_MODIFIED
        {
            return false;
        }
        let headers = response.headers();
        if headers.contains_key(header::CONTENT_ENCODING) {
            return false;
        }
        if let Some(exact) = response.body().size_hint().exact() {
            if exact < MIN_COMPRESS_BYTES {
                return false;
            }
        }
        let Some(ct) = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
        else {
            return false;
        };
        let mime = ct.split(';').next().unwrap_or("").trim();
        is_compressible_mime(mime)
    }
}

/// Pure MIME allow-list: compresses JSON/JS/CSS/HTML/XML/SVG/plain text,
/// explicitly rejecting `text/event-stream` and binary/media types.
pub fn is_compressible_mime(mime: &str) -> bool {
    if mime.eq_ignore_ascii_case("text/event-stream") {
        return false;
    }
    if mime.len() >= 5 && mime[..5].eq_ignore_ascii_case("text/") {
        return true;
    }
    mime.eq_ignore_ascii_case("application/json")
        || mime.eq_ignore_ascii_case("application/problem+json")
        || mime.eq_ignore_ascii_case("application/manifest+json")
        || mime.eq_ignore_ascii_case("application/javascript")
        || mime.eq_ignore_ascii_case("application/xml")
        || mime.eq_ignore_ascii_case("image/svg+xml")
}

/// Build the shared `br` + `gzip` HTTP compression middleware layer.
pub fn compression_layer() -> CompressionLayer<CompressibleResponse> {
    CompressionLayer::new()
        .br(true)
        .gzip(true)
        .quality(CompressionLevel::Fastest)
        .compress_when(CompressibleResponse)
}

/// Parse an `Accept-Encoding` header (honoring `q=` weights and `;q=0`
/// exclusions), preferring `br` over `gzip` when both have equal quality.
pub fn negotiate_encoding(accept_encoding: Option<&str>) -> StaticEncoding {
    let Some(header) = accept_encoding else {
        return StaticEncoding::Identity;
    };
    let mut br_q: f32 = 0.0;
    let mut gzip_q: f32 = 0.0;
    for part in header.split(',') {
        let mut pieces = part.split(';');
        let coding = pieces.next().unwrap_or("").trim();
        let mut q: f32 = 1.0;
        for param in pieces {
            let trimmed = param.trim();
            if let Some(val) = trimmed
                .strip_prefix("q=")
                .or_else(|| trimmed.strip_prefix("Q="))
            {
                q = val.trim().parse::<f32>().unwrap_or(0.0).clamp(0.0, 1.0);
            }
        }
        if coding.eq_ignore_ascii_case("br") {
            br_q = br_q.max(q);
        } else if coding.eq_ignore_ascii_case("gzip") || coding.eq_ignore_ascii_case("x-gzip") {
            gzip_q = gzip_q.max(q);
        }
    }
    if br_q > 0.0 && br_q >= gzip_q {
        StaticEncoding::Brotli
    } else if gzip_q > 0.0 {
        StaticEncoding::Gzip
    } else {
        StaticEncoding::Identity
    }
}

/// RFC 9110 `If-None-Match` matcher supporting strong/weak ETags, lists, and `*`.
pub fn etag_matches(if_none_match: &str, current_etag: &str) -> bool {
    let target = strip_weak(current_etag);
    if_none_match.split(',').any(|raw| {
        let tag = raw.trim();
        tag == "*" || strip_weak(tag) == target
    })
}

fn strip_weak(tag: &str) -> &str {
    tag.trim()
        .strip_prefix("W/")
        .or_else(|| tag.trim().strip_prefix("w/"))
        .unwrap_or_else(|| tag.trim())
}

/// Compute a short 16-hex-char SHA-256 fingerprint for static asset ETags.
pub fn short_sha256_hex(raw: &[u8]) -> String {
    let digest = Sha256::digest(raw);
    let mut out = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Pre-compress static asset bytes once with gzip (default compression level).
pub fn precompress_gzip(raw: &[u8]) -> Bytes {
    let mut enc = GzEncoder::new(Vec::with_capacity(raw.len() / 4), Compression::default());
    let _ = enc.write_all(raw);
    Bytes::from(enc.finish().unwrap_or_else(|_| raw.to_vec()))
}

/// Pre-compress static asset bytes once with brotli (quality 5, 4 MiB window).
pub fn precompress_brotli(raw: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(raw.len() / 5);
    {
        let mut enc = brotli::CompressorWriter::new(&mut out, 4096, 6, 22);
        let _ = enc.write_all(raw);
    }
    Bytes::from(out)
}

/// Fast gzip compression for lazily-cached dynamic API snapshots.
pub fn fast_gzip(raw: &[u8]) -> Bytes {
    let mut enc = GzEncoder::new(Vec::with_capacity(raw.len() / 6), Compression::fast());
    let _ = enc.write_all(raw);
    Bytes::from(enc.finish().unwrap_or_else(|_| raw.to_vec()))
}

/// Fast brotli compression (quality 4) for lazily-cached dynamic API snapshots.
pub fn fast_brotli(raw: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(raw.len() / 6);
    {
        let mut enc = brotli::CompressorWriter::new(&mut out, 4096, 4, 20);
        let _ = enc.write_all(raw);
    }
    Bytes::from(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;

    #[test]
    fn predicate_skips_sse_binary_tiny_and_precompressed_responses() {
        let big = "x".repeat(1024);
        let make = |ct: &str, body: Body, enc: Option<&str>| {
            let mut b = Response::builder().header(header::CONTENT_TYPE, ct);
            if let Some(e) = enc {
                b = b.header(header::CONTENT_ENCODING, e);
            }
            b.body(body).unwrap()
        };
        let pred = CompressibleResponse;
        assert!(pred.should_compress(&make("application/json", Body::from(big.clone()), None)));
        assert!(pred.should_compress(&make(
            "text/html; charset=utf-8",
            Body::from(big.clone()),
            None
        )));
        assert!(!pred.should_compress(&make("text/event-stream", Body::from(big.clone()), None)));
        assert!(!pred.should_compress(&make(
            "application/octet-stream",
            Body::from(big.clone()),
            None
        )));
        assert!(!pred.should_compress(&make("image/png", Body::from(big.clone()), None)));
        assert!(!pred.should_compress(&make("application/json", Body::from(big), Some("gzip"))));
        assert!(!pred.should_compress(&make(
            "application/json",
            Body::from(r#"{"ok":true}"#),
            None
        )));
    }

    #[test]
    fn encoding_negotiation_and_etag_matching_follow_rfc9110() {
        assert_eq!(
            negotiate_encoding(Some("gzip, deflate, br")),
            StaticEncoding::Brotli
        );
        assert_eq!(
            negotiate_encoding(Some("gzip;q=1.0, br;q=0")),
            StaticEncoding::Gzip
        );
        assert_eq!(
            negotiate_encoding(Some("gzip;q=0.9, br;q=0.5")),
            StaticEncoding::Gzip
        );
        assert_eq!(negotiate_encoding(None), StaticEncoding::Identity);
        assert!(etag_matches(r#"W/"a-123""#, r#""a-123""#));
        assert!(etag_matches(r#""other", "a-123""#, r#""a-123""#));
        assert!(etag_matches("*", r#""a-123""#));
        assert!(!etag_matches(r#""other""#, r#""a-123""#));
    }
}

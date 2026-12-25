//! Single-binary SPA embed with compile-time chunk whitelist (`build.rs`),
//! startup SHA-256 ETag, `304 Not Modified`, and lazy one-time pre-compressed
//! Brotli / Gzip zero-copy serving.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;

use crate::http_perf::{
    etag_matches, negotiate_encoding, precompress_brotli, precompress_gzip, short_sha256_hex,
    StaticEncoding,
};
use crate::AppState;

include!("spa_assets_gen.rs");

const INDEX_HTML: &str = include_str!("../spa/dist/index.html");

struct PrecompressedAsset {
    raw: Bytes,
    gzip: Option<Bytes>,
    brotli: Option<Bytes>,
    etag_raw: String,
    etag_gzip: String,
    etag_brotli: String,
    content_type: &'static str,
    cache_control: &'static str,
}

impl PrecompressedAsset {
    fn build(
        bytes: &'static [u8],
        content_type: &'static str,
        cache_control: &'static str,
        compress: bool,
    ) -> Self {
        let hash = short_sha256_hex(bytes);
        let (gzip, brotli) = if compress {
            (
                Some(precompress_gzip(bytes)),
                Some(precompress_brotli(bytes)),
            )
        } else {
            (None, None)
        };
        Self {
            raw: Bytes::from_static(bytes),
            gzip,
            brotli,
            etag_raw: format!("\"s-{hash}\""),
            etag_gzip: format!("\"s-{hash}-gz\""),
            etag_brotli: format!("\"s-{hash}-br\""),
            content_type,
            cache_control,
        }
    }

    fn serve(&self, headers: &HeaderMap) -> Response {
        let accept = headers
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok());
        let chosen = if self.gzip.is_some() || self.brotli.is_some() {
            negotiate_encoding(accept)
        } else {
            StaticEncoding::Identity
        };
        let (encoding, etag, payload) = match chosen {
            StaticEncoding::Brotli => match &self.brotli {
                Some(b) => (StaticEncoding::Brotli, self.etag_brotli.as_str(), b.clone()),
                None => (
                    StaticEncoding::Identity,
                    self.etag_raw.as_str(),
                    self.raw.clone(),
                ),
            },
            StaticEncoding::Gzip => match &self.gzip {
                Some(g) => (StaticEncoding::Gzip, self.etag_gzip.as_str(), g.clone()),
                None => (
                    StaticEncoding::Identity,
                    self.etag_raw.as_str(),
                    self.raw.clone(),
                ),
            },
            StaticEncoding::Identity => (
                StaticEncoding::Identity,
                self.etag_raw.as_str(),
                self.raw.clone(),
            ),
        };

        let vary = self.gzip.is_some() || self.brotli.is_some();
        if headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|inm| etag_matches(inm, etag))
        {
            let mut b = Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(header::ETAG, etag)
                .header(header::CACHE_CONTROL, self.cache_control);
            if vary {
                b = b.header(header::VARY, "Accept-Encoding");
            }
            return b
                .body(Body::empty())
                .unwrap_or_else(|_| StatusCode::NOT_MODIFIED.into_response());
        }

        let mut b = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, self.content_type)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, self.cache_control);
        if vary {
            b = b.header(header::VARY, "Accept-Encoding");
        }
        if let Some(enc) = encoding.header_value() {
            b = b.header(header::CONTENT_ENCODING, HeaderValue::from_static(enc));
        }
        b.body(Body::from(payload))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
}

struct LazyAssetSlot {
    def: &'static EmbeddedStaticDef,
    compiled: OnceLock<PrecompressedAsset>,
}

impl LazyAssetSlot {
    fn get(&self) -> &PrecompressedAsset {
        self.compiled.get_or_init(|| {
            PrecompressedAsset::build(
                self.def.bytes,
                self.def.content_type,
                self.def.cache_control,
                self.def.compress,
            )
        })
    }
}

fn index_asset() -> &'static PrecompressedAsset {
    static ASSET: OnceLock<PrecompressedAsset> = OnceLock::new();
    ASSET.get_or_init(|| {
        PrecompressedAsset::build(
            INDEX_HTML.as_bytes(),
            "text/html; charset=utf-8",
            "no-cache",
            true,
        )
    })
}

fn static_registry() -> &'static HashMap<&'static str, LazyAssetSlot> {
    static REGISTRY: OnceLock<HashMap<&'static str, LazyAssetSlot>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        EMBEDDED_STATIC_ASSETS
            .iter()
            .map(|def| {
                (
                    def.name,
                    LazyAssetSlot {
                        def,
                        compiled: OnceLock::new(),
                    },
                )
            })
            .collect()
    })
}

/// SPA shell: compile-time-embedded `spa/dist/index.html` with ETag & br/gzip.
pub async fn index(State(_state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    index_asset().serve(&headers)
}

/// Normalize trailing slashes on SPA category paths (`/agent/` → `/agent`) so
/// relative `./static/*` asset references in `index.html` resolve at origin
/// root while preserving query strings.
pub async fn redirect_without_trailing_slash(uri: Uri) -> Response {
    let trimmed = uri.path().trim_end_matches('/');
    let target = if trimmed.is_empty() { "/" } else { trimmed };
    let location = match uri.query() {
        Some(q) if !q.is_empty() => format!("{target}?{q}"),
        _ => target.to_owned(),
    };
    Redirect::temporary(&location).into_response()
}

/// Mount all SPA shell paths (`/`, `/project`, `/agent`, `/ontology`, `/admin`),
/// their trailing-slash normalizers, and compile-time whitelisted `/static/:name`.
pub fn attach_routes(app: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
    let mut router = app
        .route("/", get(index))
        .route("/static/:name", get(static_asset));
    for &path in opencoder_core::identity::permissions::SPA_CATEGORY_PATHS {
        router = router
            .route(path, get(index))
            .route(&format!("{path}/"), get(redirect_without_trailing_slash));
    }
    router
}

/// Whitelisted static build outputs (`/static/:name`). Anything outside the
/// compile-time dist manifest is 404 — no filesystem access, no traversal.
pub async fn static_asset(Path(name): Path<String>, headers: HeaderMap) -> Response {
    let Some(slot) = static_registry().get(name.as_str()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut resp = slot.get().serve(&headers);
    if name == "download-sw.js" {
        resp.headers_mut().insert(
            HeaderName::from_static("service-worker-allowed"),
            HeaderValue::from_static("/"),
        );
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    async fn body(resp: Response) -> Vec<u8> {
        axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap()
            .to_vec()
    }

    #[test]
    fn bundle_bootstraps_the_react_root() {
        assert!(INDEX_HTML.contains(r#"id="root""#));
        let app_js = std::str::from_utf8(static_registry()["app.js"].def.bytes)
            .expect("app.js must be valid UTF-8");
        assert!(
            app_js.contains("createRoot"),
            "bundle must create a React root"
        );
        assert!(
            app_js.contains(r#"getElementById("root")"#)
                || app_js.contains("getElementById('root')"),
            "bundle must mount into #root"
        );
        assert!(
            static_registry()
                .keys()
                .any(|k| k.starts_with("chunk-") && k.ends_with(".js")),
            "expected lazy chunk-*.js files in compile-time whitelist"
        );
    }

    #[tokio::test]
    async fn static_whitelist_serves_bundle_and_rejects_unknown() {
        let js = static_asset(Path("app.js".to_string()), HeaderMap::new()).await;
        assert_eq!(js.status(), StatusCode::OK);
        assert_eq!(
            js.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/javascript"
        );

        let css = static_asset(Path("app.css".to_string()), HeaderMap::new()).await;
        assert_eq!(css.status(), StatusCode::OK);
        assert_eq!(css.headers().get(header::CONTENT_TYPE).unwrap(), "text/css");

        let icon = static_asset(Path("favicon.png".to_string()), HeaderMap::new()).await;
        assert_eq!(icon.status(), StatusCode::OK);
        assert_eq!(
            icon.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
        assert!(icon.headers().get(header::CONTENT_ENCODING).is_none());
        assert!(
            !body(icon).await.is_empty(),
            "favicon.png must be non-empty"
        );

        let manifest =
            static_asset(Path("manifest.webmanifest".to_string()), HeaderMap::new()).await;
        assert_eq!(manifest.status(), StatusCode::OK);
        assert_eq!(
            manifest.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/manifest+json"
        );
        let manifest_body = body(manifest).await;
        assert!(std::str::from_utf8(&manifest_body)
            .unwrap()
            .contains("\"display\": \"standalone\""));

        let sw = static_asset(Path("download-sw.js".to_string()), HeaderMap::new()).await;
        assert_eq!(sw.status(), StatusCode::OK);
        assert_eq!(
            sw.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        assert_eq!(
            sw.headers()
                .get("service-worker-allowed")
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );

        for name in ["nope.js", "index.html", "../app.js"] {
            let miss = static_asset(Path(name.to_string()), HeaderMap::new()).await;
            assert_eq!(miss.status(), StatusCode::NOT_FOUND, "{name} must 404");
        }
    }

    #[tokio::test]
    async fn precompressed_br_gzip_and_etag_304_roundtrip() {
        let app_js_bytes = static_registry()["app.js"].def.bytes;
        let mut h_br = HeaderMap::new();
        h_br.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, br"),
        );
        let resp_br = static_asset(Path("app.js".to_string()), h_br.clone()).await;
        assert_eq!(resp_br.status(), StatusCode::OK);
        assert_eq!(
            resp_br.headers().get(header::CONTENT_ENCODING).unwrap(),
            "br"
        );
        assert_eq!(
            resp_br.headers().get(header::VARY).unwrap(),
            "Accept-Encoding"
        );
        let etag_br = resp_br
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let br_bytes = body(resp_br).await;
        assert!(
            br_bytes.len() * 100 < app_js_bytes.len() * 35,
            "expected >=65% brotli reduction on app.js (raw={}, br={})",
            app_js_bytes.len(),
            br_bytes.len()
        );
        let mut decoded = Vec::new();
        brotli::Decompressor::new(&br_bytes[..], 4096)
            .read_to_end(&mut decoded)
            .unwrap();
        assert_eq!(decoded.as_slice(), app_js_bytes);

        h_br.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&etag_br).unwrap(),
        );
        let resp_304 = static_asset(Path("app.js".to_string()), h_br).await;
        assert_eq!(resp_304.status(), StatusCode::NOT_MODIFIED);
        assert!(body(resp_304).await.is_empty());

        let mut h_gz = HeaderMap::new();
        h_gz.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        let resp_gz = static_asset(Path("app.js".to_string()), h_gz).await;
        assert_eq!(resp_gz.status(), StatusCode::OK);
        assert_eq!(
            resp_gz.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip"
        );
        let gz_bytes = body(resp_gz).await;
        let mut gz_decoded = Vec::new();
        flate2::read::GzDecoder::new(&gz_bytes[..])
            .read_to_end(&mut gz_decoded)
            .unwrap();
        assert_eq!(gz_decoded.as_slice(), app_js_bytes);
    }

    #[tokio::test]
    async fn every_embedded_lazy_chunk_serves_br_and_304() {
        let mut checked = 0usize;
        for &name in static_registry().keys() {
            if !name.starts_with("chunk-") {
                continue;
            }
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("br"));
            let resp = static_asset(Path(name.to_string()), headers.clone()).await;
            assert_eq!(resp.status(), StatusCode::OK, "chunk {name} must serve 200");
            assert_eq!(resp.headers().get(header::CONTENT_ENCODING).unwrap(), "br");
            let etag = resp.headers().get(header::ETAG).unwrap().clone();
            headers.insert(header::IF_NONE_MATCH, etag);
            let resp_304 = static_asset(Path(name.to_string()), headers).await;
            assert_eq!(resp_304.status(), StatusCode::NOT_MODIFIED);
            checked += 1;
        }
        assert!(
            checked >= 5,
            "expected multiple lazy chunks, found {checked}"
        );
    }

    fn static_refs(shell: &'static str) -> Vec<String> {
        let mut names = Vec::new();
        let mut rest = shell;
        while let Some(pos) = rest.find("static/") {
            let after = &rest[pos + "static/".len()..];
            let name: String = after.chars().take_while(|c| *c != '"').collect();
            rest = after;
            if !name.is_empty() {
                names.push(name);
            }
        }
        names
    }

    #[tokio::test]
    async fn shell_references_resolve_through_the_whitelist() {
        let refs = static_refs(INDEX_HTML);
        assert!(
            !refs.is_empty(),
            "shell must reference at least one static asset"
        );
        for name in refs {
            let resp = static_asset(Path(name.clone()), HeaderMap::new()).await;
            assert_eq!(
                resp.status(),
                StatusCode::OK,
                "shell references static/{name} but the whitelist does not serve it"
            );
        }
    }

    #[test]
    fn shell_has_no_external_references() {
        assert!(!INDEX_HTML.contains("src=\"http"), "no external scripts");
        assert!(!INDEX_HTML.contains("href=\"http"), "no external styles");
        assert!(!INDEX_HTML.contains("//cdn"), "no CDN references");
    }

    #[test]
    fn shell_is_the_console_entry() {
        assert!(INDEX_HTML.contains("<div id=\"root\">"));
        assert!(INDEX_HTML.contains("Opencoder"));
    }
}

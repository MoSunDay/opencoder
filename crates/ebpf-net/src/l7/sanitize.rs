//! Pure HTTP request host validation and RFC 9110 hop-by-hop header sanitization
//! for the eBPF L7 transparent proxy.

use crate::l7::policy::normalize_host;
use http::header::{HeaderName, CONNECTION, HOST, TE};
use http::{HeaderMap, Request};

/// Standard RFC 9110 / legacy proxy hop-by-hop header names removed before
/// forwarding upstream. (`transfer-encoding` is managed by `hyper`'s framing
/// layer and intentionally left untouched here so chunked bodies stream intact.)
const STATIC_HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "trailer",
    "upgrade",
];

/// Validate `Host` headers and URI authority against request-smuggling conflicts
/// and return the single effective host string (or `None` if neither is present).
///
/// Rejects:
/// - multiple `Host` header occurrences (`multiple_host_headers`),
/// - non-UTF8 / non-ASCII `Host` header values (`invalid_host_header`),
/// - conflicting URI authority vs `Host` header (`conflicting_host_authority`).
pub fn validate_and_extract_host<B>(req: &Request<B>) -> Result<Option<String>, &'static str> {
    let mut host_values = req.headers().get_all(HOST).iter();
    let header_host = match (host_values.next(), host_values.next()) {
        (None, _) => None,
        (Some(_), Some(_)) => return Err("multiple_host_headers"),
        (Some(val), None) => {
            let s = val.to_str().map_err(|_| "invalid_host_header")?;
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err("invalid_host_header");
            }
            Some(trimmed.to_owned())
        }
    };

    let uri_authority = req.uri().authority().map(|a| a.as_str().to_owned());

    match (uri_authority, header_host) {
        (Some(auth), Some(hdr)) => {
            let norm_auth = normalize_host(&auth).ok_or("invalid_host_header")?;
            let norm_hdr = normalize_host(&hdr).ok_or("invalid_host_header")?;
            if norm_auth != norm_hdr {
                return Err("conflicting_host_authority");
            }
            if explicit_port(&auth) != explicit_port(&hdr)
                && explicit_port(&auth).is_some()
                && explicit_port(&hdr).is_some()
            {
                return Err("conflicting_host_authority");
            }
            Ok(Some(auth))
        }
        (Some(auth), None) => Ok(Some(auth)),
        (None, Some(hdr)) => Ok(Some(hdr)),
        (None, None) => Ok(None),
    }
}

fn explicit_port(authority: &str) -> Option<&str> {
    let trimmed = authority.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let idx = rest.find(']')?;
        rest[idx + 1..].strip_prefix(':')
    } else {
        let (_, port) = trimmed.rsplit_once(':')?;
        (!port.is_empty()).then_some(port)
    }
}

/// Strip RFC 9110 hop-by-hop headers (both static headers and every header name
/// nominated by `Connection` headers). When `preserve_grpc_te` is true, keeps
/// `TE: trailers` required by gRPC over HTTP/2.
pub fn strip_hop_by_hop_headers(headers: &mut HeaderMap, preserve_grpc_te: bool) {
    let mut dynamic_names: Vec<HeaderName> = Vec::new();
    for val in headers.get_all(CONNECTION) {
        if let Ok(text) = val.to_str() {
            for token in text.split(',') {
                let name = token.trim();
                if name.is_empty() {
                    continue;
                }
                if let Ok(parsed) = HeaderName::from_bytes(name.as_bytes()) {
                    dynamic_names.push(parsed);
                }
            }
        }
    }

    for name in dynamic_names {
        if preserve_grpc_te && name == TE {
            continue;
        }
        headers.remove(&name);
    }

    for &name in STATIC_HOP_BY_HOP {
        headers.remove(name);
    }

    if preserve_grpc_te {
        let keep_trailers = headers
            .get(TE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("trailers"));
        if !keep_trailers {
            headers.remove(TE);
        }
    } else {
        headers.remove(TE);
    }
}

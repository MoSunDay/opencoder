//! Unified HTTP/1.1 & HTTP/2 (`h2` / `h2c` / `gRPC`) L7 policy enforcer built on
//! `hyper 1.x`. Evaluates every request / multiplexed HTTP/2 stream independently,
//! returning `403 Forbidden` (plus `grpc-status: 7` for gRPC) on violating streams
//! without tearing down sibling streams on the same HTTP/2 connection.

use crate::abi::OrigDstVal;
use crate::l7::policy::{
    evaluate_l7_http, normalize_host, verify_host_dns_binding, AuditLogStore, L7HttpDecision,
    L7PolicyStore,
};
use crate::l7::sanitize::{strip_hop_by_hop_headers, validate_and_extract_host};
use crate::l7::upstream_pool::{wrap_pooled_response, PoolKey, UpstreamPool};
use anyhow::{anyhow, Result};
use bytes::Bytes;
use http::header::{CONTENT_TYPE, HOST};
use http::{Request, Response, StatusCode, Uri};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use opencoder_core::fleet::{EbpfAuditEvent, L7Proto};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

pub type ProxyBody = BoxBody<Bytes, hyper::Error>;

#[derive(Clone)]
pub struct L7ConnContext {
    pub orig: OrigDstVal,
    pub orig_addr: SocketAddr,
    pub tls_sni: Option<String>,
    pub upstream_scheme: &'static str,
    pub verify_dns_binding: bool,
    pub dns_overrides: Arc<BTreeMap<String, Vec<IpAddr>>>,
    pub policies: Arc<L7PolicyStore>,
    pub audit: Arc<AuditLogStore>,
    pub upstream_pool: Arc<UpstreamPool>,
}

fn empty_error(e: Infallible) -> hyper::Error {
    match e {}
}

fn forbidden_response(reason: &str, is_grpc: bool) -> Response<ProxyBody> {
    let body = Full::new(Bytes::from(format!(
        "403 Forbidden (opencoder eBPF L7: {reason})\n"
    )))
    .map_err(empty_error)
    .boxed();
    let mut builder = Response::builder()
        .status(StatusCode::FORBIDDEN)
        .header("x-opencoder-ebpf-decision", "deny")
        .header("x-opencoder-ebpf-reason", reason);
    if is_grpc {
        builder = builder
            .header(CONTENT_TYPE, "application/grpc")
            .header("grpc-status", "7")
            .header("grpc-message", reason);
    }
    builder.body(body).expect("valid 403 response")
}

fn upstream_error_response(msg: &str) -> Response<ProxyBody> {
    let body = Full::new(Bytes::from(format!("502 Bad Gateway ({msg})\n")))
        .map_err(empty_error)
        .boxed();
    Response::builder()
        .status(StatusCode::BAD_GATEWAY)
        .body(body)
        .expect("valid 502 response")
}

fn classify_l7_proto<B>(req: &Request<B>, is_h2: bool) -> L7Proto {
    if is_h2 {
        let is_grpc = req
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/grpc"));
        if is_grpc {
            L7Proto::Grpc
        } else {
            L7Proto::Http2
        }
    } else {
        L7Proto::Http1
    }
}

fn proto_label(proto: L7Proto) -> &'static str {
    match proto {
        L7Proto::Http1 => "http1",
        L7Proto::Http2 => "http2",
        L7Proto::Grpc => "grpc",
    }
}

struct L7AuditMeta<'a> {
    operator_id: String,
    proto: &'a str,
    host: Option<String>,
    method: Option<String>,
    path: Option<String>,
    decision: &'a str,
    reason: Option<&'a str>,
}

fn record_l7_audit(ctx: &L7ConnContext, meta: L7AuditMeta<'_>) {
    ctx.audit.push(EbpfAuditEvent {
        ts_ms: chrono::Utc::now().timestamp_millis(),
        operator_id: meta.operator_id,
        uid: ctx.orig.uid,
        pid: ctx.orig.pid,
        comm: ctx.orig.comm_str(),
        layer: "l7".into(),
        proto: meta.proto.into(),
        dst: ctx.orig_addr.to_string(),
        host: meta.host,
        method: meta.method,
        path: meta.path,
        decision: meta.decision.into(),
        reason: meta.reason.map(str::to_owned),
    });
}

async fn check_http_policy(
    ctx: &L7ConnContext,
    req: &Request<Incoming>,
    is_h2: bool,
) -> Result<(), Box<Response<ProxyBody>>> {
    let proto = classify_l7_proto(req, is_h2);
    let is_grpc = proto == L7Proto::Grpc;
    let method = req.method().as_str().to_owned();
    let path = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_owned())
        .unwrap_or_else(|| "/".into());

    let raw_host = match validate_and_extract_host(req) {
        Ok(host) => host,
        Err(reason) => {
            let op_id = ctx
                .policies
                .get(ctx.orig.uid)
                .map(|p| p.operator_id.clone())
                .unwrap_or_else(|| format!("uid-{}", ctx.orig.uid));
            record_l7_audit(
                ctx,
                L7AuditMeta {
                    operator_id: op_id,
                    proto: proto_label(proto),
                    host: None,
                    method: Some(method),
                    path: Some(path),
                    decision: "deny",
                    reason: Some(reason),
                },
            );
            return Err(Box::new(forbidden_response(reason, is_grpc)));
        }
    };

    let Some(policy) = ctx.policies.get(ctx.orig.uid) else {
        record_l7_audit(
            ctx,
            L7AuditMeta {
                operator_id: format!("uid-{}", ctx.orig.uid),
                proto: proto_label(proto),
                host: raw_host,
                method: Some(method),
                path: Some(path),
                decision: "deny",
                reason: Some("no_l7_policy"),
            },
        );
        return Err(Box::new(forbidden_response("no_l7_policy", is_grpc)));
    };

    if let L7HttpDecision::Deny(reason) = evaluate_l7_http(
        &policy,
        proto,
        raw_host.as_deref(),
        &method,
        &path,
        ctx.tls_sni.as_deref(),
    ) {
        record_l7_audit(
            ctx,
            L7AuditMeta {
                operator_id: policy.operator_id.clone(),
                proto: proto_label(proto),
                host: raw_host,
                method: Some(method),
                path: Some(path),
                decision: "deny",
                reason: Some(reason),
            },
        );
        return Err(Box::new(forbidden_response(reason, is_grpc)));
    }

    if ctx.verify_dns_binding {
        let norm_host = raw_host.as_deref().and_then(normalize_host);
        let verified_via_sni = match (ctx.tls_sni.as_deref().and_then(normalize_host), &norm_host) {
            (Some(sni), Some(host)) => sni == *host,
            _ => false,
        };
        if !verified_via_sni {
            let host_ok = match norm_host {
                Some(norm) => {
                    verify_host_dns_binding(&norm, ctx.orig_addr.ip(), &ctx.dns_overrides).await
                }
                None => false,
            };
            if !host_ok {
                record_l7_audit(
                    ctx,
                    L7AuditMeta {
                        operator_id: policy.operator_id.clone(),
                        proto: proto_label(proto),
                        host: raw_host,
                        method: Some(method),
                        path: Some(path),
                        decision: "deny",
                        reason: Some("dns_ip_mismatch"),
                    },
                );
                return Err(Box::new(forbidden_response("dns_ip_mismatch", is_grpc)));
            }
        }
    }

    record_l7_audit(
        ctx,
        L7AuditMeta {
            operator_id: policy.operator_id.clone(),
            proto: proto_label(proto),
            host: raw_host,
            method: Some(method),
            path: Some(path),
            decision: "allow",
            reason: None,
        },
    );
    Ok(())
}

fn prepare_http1_upstream_request(mut req: Request<Incoming>) -> Request<Incoming> {
    let pq = req
        .uri()
        .path_and_query()
        .cloned()
        .unwrap_or_else(|| http::uri::PathAndQuery::from_static("/"));
    *req.uri_mut() = Uri::from(pq);
    strip_hop_by_hop_headers(req.headers_mut(), false);
    req
}

fn prepare_http2_upstream_request(
    mut req: Request<Incoming>,
    scheme: &'static str,
    fallback_host: Option<&str>,
) -> Result<Request<Incoming>> {
    let authority = req
        .uri()
        .authority()
        .map(|a| a.as_str().to_owned())
        .or_else(|| {
            req.headers()
                .get(HOST)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        })
        .or_else(|| fallback_host.map(str::to_owned))
        .ok_or_else(|| anyhow!("missing authority for upstream HTTP/2 request"))?;
    let pq = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/");
    let uri = Uri::builder()
        .scheme(scheme)
        .authority(authority.as_str())
        .path_and_query(pq)
        .build()?;
    let is_grpc = req
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/grpc"));
    *req.uri_mut() = uri;
    req.headers_mut().remove(HOST);
    strip_hop_by_hop_headers(req.headers_mut(), is_grpc);
    Ok(req)
}

async fn open_http1_sender<U, F, Fut>(
    open_upstream: &F,
) -> Result<hyper::client::conn::http1::SendRequest<ProxyBody>>
where
    U: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<U>> + Send + 'static,
{
    let upstream_io = open_upstream().await?;
    let (sender, conn) =
        hyper::client::conn::http1::handshake::<_, ProxyBody>(TokioIo::new(upstream_io)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(sender)
}

fn clone_empty_request_head(req: &Request<Incoming>) -> Option<Request<ProxyBody>> {
    if !req.body().is_end_stream() {
        return None;
    }
    let mut builder = Request::builder()
        .method(req.method().clone())
        .uri(req.uri().clone())
        .version(req.version());
    if let Some(headers) = builder.headers_mut() {
        *headers = req.headers().clone();
    }
    builder
        .body(Full::new(Bytes::new()).map_err(empty_error).boxed())
        .ok()
}

/// Serve a cleartext or TLS-terminated HTTP/1.1 connection, forwarding allowed requests
/// via the bounded `(orig_addr, tls_sni)` keep-alive `UpstreamPool` with automatic
/// fresh-connection creation and stale-EOF self-healing.
pub async fn serve_http1<C, U, F, Fut>(
    client_io: C,
    ctx: L7ConnContext,
    open_upstream: F,
) -> Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    U: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<U>> + Send + 'static,
{
    let open_upstream = Arc::new(open_upstream);
    let svc = service_fn(move |req: Request<Incoming>| {
        let ctx = ctx.clone();
        let open_upstream = Arc::clone(&open_upstream);
        async move {
            if let Err(resp) = check_http_policy(&ctx, &req, false).await {
                return Ok::<_, Infallible>(*resp);
            }
            let pool_key = PoolKey::new(ctx.orig_addr, ctx.tls_sni.clone());
            let out_req = prepare_http1_upstream_request(req);
            let retry_head = clone_empty_request_head(&out_req);
            let boxed_req = out_req.map(|b| b.boxed());

            if let Some(mut sender) = ctx.upstream_pool.checkout_ready(&pool_key).await {
                match sender.send_request(boxed_req).await {
                    Ok(resp) => {
                        return Ok(wrap_pooled_response(
                            resp,
                            Arc::clone(&ctx.upstream_pool),
                            pool_key,
                            sender,
                        ));
                    }
                    Err(err) => {
                        ctx.upstream_pool.record_stale_drop();
                        let Some(retry_req) = retry_head else {
                            return Ok(upstream_error_response(&err.to_string()));
                        };
                        let mut fresh = match open_http1_sender(open_upstream.as_ref()).await {
                            Ok(s) => s,
                            Err(e) => return Ok(upstream_error_response(&e.to_string())),
                        };
                        return match fresh.send_request(retry_req).await {
                            Ok(resp) => Ok(wrap_pooled_response(
                                resp,
                                Arc::clone(&ctx.upstream_pool),
                                pool_key,
                                fresh,
                            )),
                            Err(e) => Ok(upstream_error_response(&e.to_string())),
                        };
                    }
                }
            }

            let mut sender = match open_http1_sender(open_upstream.as_ref()).await {
                Ok(s) => s,
                Err(e) => return Ok(upstream_error_response(&e.to_string())),
            };
            match sender.send_request(boxed_req).await {
                Ok(resp) => Ok(wrap_pooled_response(
                    resp,
                    Arc::clone(&ctx.upstream_pool),
                    pool_key,
                    sender,
                )),
                Err(e) => Ok(upstream_error_response(&e.to_string())),
            }
        }
    });

    hyper::server::conn::http1::Builder::new()
        .preserve_header_case(true)
        .serve_connection(TokioIo::new(client_io), svc)
        .await?;
    Ok(())
}

/// Serve a multiplexed HTTP/2 (`h2c` or `MitmL7 h2` / `gRPC`) connection over a shared
/// upstream HTTP/2 connection. Each stream is evaluated independently!
pub async fn serve_http2<C, U>(client_io: C, upstream_io: U, ctx: L7ConnContext) -> Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    U: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, conn) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .handshake(TokioIo::new(upstream_io))
        .await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let svc = service_fn(move |req: Request<Incoming>| {
        let ctx = ctx.clone();
        let mut sender = sender.clone();
        async move {
            if let Err(resp) = check_http_policy(&ctx, &req, true).await {
                return Ok::<_, Infallible>(*resp);
            }
            let out_req = match prepare_http2_upstream_request(
                req,
                ctx.upstream_scheme,
                ctx.tls_sni.as_deref(),
            ) {
                Ok(r) => r,
                Err(e) => return Ok(upstream_error_response(&e.to_string())),
            };
            match sender.send_request(out_req).await {
                Ok(resp) => Ok(resp.map(|b| b.boxed())),
                Err(e) => Ok(upstream_error_response(&e.to_string())),
            }
        }
    });

    hyper::server::conn::http2::Builder::new(TokioExecutor::new())
        .serve_connection(TokioIo::new(client_io), svc)
        .await?;
    Ok(())
}

/// Helper connecting plain TCP upstream to `addr` (runs as root daemon -> eBPF fast-path exempt).
pub async fn connect_plain_upstream(addr: SocketAddr) -> Result<TcpStream> {
    let stream = TcpStream::connect(addr).await?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// Send a real HTTP/2 prior-knowledge (`h2c` / `gRPC`) request over `proxy_addr`
/// and return `(status_code, body_text, optional_grpc_status)`.
pub async fn send_h2c_request(
    proxy_addr: SocketAddr,
    host: &str,
    method: &str,
    path: &str,
    content_type: Option<&str>,
) -> Result<(u16, String, Option<String>)> {
    let tcp = TcpStream::connect(proxy_addr).await?;
    let (mut sender, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tcp)).await?;
    let driver = tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut req_builder = Request::builder()
        .method(method)
        .uri(format!("http://{host}{path}"))
        .header(HOST, host);
    if let Some(ct) = content_type {
        req_builder = req_builder.header(CONTENT_TYPE, ct);
    }
    let req = req_builder.body(Full::new(Bytes::new()).map_err(empty_error).boxed())?;
    let resp = sender.send_request(req).await?;
    let status = resp.status().as_u16();
    let grpc_status = resp
        .headers()
        .get("grpc-status")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = resp.into_body().collect().await?.to_bytes();
    driver.abort();
    Ok((
        status,
        String::from_utf8_lossy(&body).into_owned(),
        grpc_status,
    ))
}

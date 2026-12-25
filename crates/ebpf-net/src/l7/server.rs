//! Async Tokio transparent L7 proxy server consuming eBPF-redirected TCP streams
//! (zero reliance on bypassable `HTTP_PROXY` env vars; strictly zero `iptables`).

#![cfg(target_os = "linux")]

use crate::abi::OrigDstVal;
use crate::engine::PeerOrigDstLookup;
use crate::l7::http_handler::{connect_plain_upstream, serve_http1, serve_http2, L7ConnContext};
use crate::l7::mitm_ca::{build_upstream_tls_config, MitmCaAuthority};
use crate::l7::policy::{
    evaluate_tls_sni, normalize_host, verify_host_dns_binding, AuditLogStore, L7PolicyStore,
    TlsSniDecision,
};
use crate::l7::tls_parse::{probe_protocol, DetectedL7Protocol, ProtocolProbe, TlsClientHello};
use crate::l7::upstream_pool::UpstreamPool;
use anyhow::{anyhow, Context, Result};
use opencoder_core::fleet::EbpfAuditEvent;
use rustls::pki_types::ServerName;
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::{TlsAcceptor, TlsConnector};

const PEEK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PEEK_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone)]
pub struct L7ServerConfig {
    pub bind_v4: SocketAddr,
    pub bind_v6: Option<SocketAddr>,
    pub verify_dns_binding: bool,
    pub dns_overrides: BTreeMap<String, Vec<IpAddr>>,
    pub upstream_extra_ca_pems: Vec<String>,
}

impl Default for L7ServerConfig {
    fn default() -> Self {
        Self {
            bind_v4: SocketAddr::from(([127, 0, 0, 1], 0)),
            bind_v6: None,
            verify_dns_binding: true,
            dns_overrides: BTreeMap::new(),
            upstream_extra_ca_pems: Vec::new(),
        }
    }
}

/// Custom original-destination resolver used by both host eBPF `sockops`
/// (`PeerOrigDstLookup`) and MiniOS VirtIO-Net transparent L7 bridges.
pub type OrigDstResolver =
    Arc<dyn Fn(SocketAddr) -> Result<Option<OrigDstVal>> + Send + Sync + 'static>;

struct SharedState {
    peer_resolver: OrigDstResolver,
    policies: Arc<L7PolicyStore>,
    audit: Arc<AuditLogStore>,
    ca: Arc<MitmCaAuthority>,
    verify_dns_binding: bool,
    dns_overrides: Arc<BTreeMap<String, Vec<IpAddr>>>,
    upstream_extra_ca_pems: Arc<Vec<String>>,
    upstream_pool: Arc<UpstreamPool>,
    upstream_tls_http1: Mutex<Option<Arc<rustls::ClientConfig>>>,
    upstream_tls_h2: Mutex<Option<Arc<rustls::ClientConfig>>>,
}

impl SharedState {
    fn upstream_tls_config(&self, h2: bool) -> Result<Arc<rustls::ClientConfig>> {
        let slot = if h2 {
            &self.upstream_tls_h2
        } else {
            &self.upstream_tls_http1
        };
        if let Some(cfg) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return Ok(Arc::clone(cfg));
        }
        let alpn = if h2 {
            vec![b"h2".to_vec()]
        } else {
            vec![b"http/1.1".to_vec()]
        };
        let built = build_upstream_tls_config(&self.upstream_extra_ca_pems, alpn)?;
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        Ok(Arc::clone(guard.get_or_insert(built)))
    }
}

/// Running transparent L7 engine bound to local loopback port(s).
pub struct L7ProxyServer {
    port_v4: u16,
    port_v6: Option<u16>,
    upstream_pool: Arc<UpstreamPool>,
    tasks: Vec<JoinHandle<()>>,
}

impl L7ProxyServer {
    pub async fn start(
        peer_lookup: Arc<PeerOrigDstLookup>,
        policies: Arc<L7PolicyStore>,
        audit: Arc<AuditLogStore>,
        ca: Arc<MitmCaAuthority>,
        config: L7ServerConfig,
    ) -> Result<Self> {
        let resolver: OrigDstResolver = Arc::new(move |addr| peer_lookup.take(addr));
        Self::start_with_resolver(resolver, policies, audit, ca, config).await
    }

    pub async fn start_with_resolver(
        peer_resolver: OrigDstResolver,
        policies: Arc<L7PolicyStore>,
        audit: Arc<AuditLogStore>,
        ca: Arc<MitmCaAuthority>,
        config: L7ServerConfig,
    ) -> Result<Self> {
        Self::start_with_resolver_and_pool(
            peer_resolver,
            policies,
            audit,
            ca,
            config,
            Arc::new(UpstreamPool::new()),
        )
        .await
    }

    pub async fn start_with_resolver_and_pool(
        peer_resolver: OrigDstResolver,
        policies: Arc<L7PolicyStore>,
        audit: Arc<AuditLogStore>,
        ca: Arc<MitmCaAuthority>,
        config: L7ServerConfig,
        upstream_pool: Arc<UpstreamPool>,
    ) -> Result<Self> {
        let listener_v4 = TcpListener::bind(config.bind_v4)
            .await
            .with_context(|| format!("bind L7 IPv4 listener on {}", config.bind_v4))?;
        let port_v4 = listener_v4.local_addr()?.port();
        let shared = Arc::new(SharedState {
            peer_resolver,
            policies,
            audit,
            ca,
            verify_dns_binding: config.verify_dns_binding,
            dns_overrides: Arc::new(config.dns_overrides),
            upstream_extra_ca_pems: Arc::new(config.upstream_extra_ca_pems),
            upstream_pool: Arc::clone(&upstream_pool),
            upstream_tls_http1: Mutex::new(None),
            upstream_tls_h2: Mutex::new(None),
        });

        let mut tasks = Vec::new();
        tasks.push(spawn_accept_loop(listener_v4, Arc::clone(&shared)));

        let port_v6 = if let Some(bind_v6) = config.bind_v6 {
            let listener_v6 = TcpListener::bind(bind_v6)
                .await
                .with_context(|| format!("bind L7 IPv6 listener on {bind_v6}"))?;
            let p6 = listener_v6.local_addr()?.port();
            tasks.push(spawn_accept_loop(listener_v6, shared));
            Some(p6)
        } else {
            None
        };

        Ok(Self {
            port_v4,
            port_v6,
            upstream_pool,
            tasks,
        })
    }

    pub fn upstream_pool(&self) -> &Arc<UpstreamPool> {
        &self.upstream_pool
    }

    pub fn port_v4(&self) -> u16 {
        self.port_v4
    }

    pub fn port_v6(&self) -> Option<u16> {
        self.port_v6
    }

    pub fn shutdown(mut self) {
        for task in self.tasks.drain(..) {
            task.abort();
        }
    }
}

impl Drop for L7ProxyServer {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

fn spawn_accept_loop(listener: TcpListener, state: Arc<SharedState>) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let Ok((stream, peer_addr)) = listener.accept().await else {
                break;
            };
            let _ = stream.set_nodelay(true);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                if let Err(err) = handle_connection(stream, peer_addr, st).await {
                    tracing::debug!(%peer_addr, error = %err, "L7 connection ended");
                }
            });
        }
    })
}

/// Zero-copy prefix replay wrapper so event-driven protocol probing (`read()`)
/// can hand the exact leading bytes to TLS/HTTP/2/HTTP/1.1 handlers with zero
/// `peek()` busy-spinning.
struct PrefixedStream<S> {
    prefix: Vec<u8>,
    pos: usize,
    inner: S,
}

impl<S> PrefixedStream<S> {
    fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.pos < self.prefix.len() {
            let remaining = &self.prefix[self.pos..];
            let take = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..take]);
            self.pos += take;
            if self.pos == self.prefix.len() {
                self.prefix = Vec::new();
                self.pos = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

async fn read_protocol(stream: &mut TcpStream) -> Result<(DetectedL7Protocol, Vec<u8>)> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 2048];
    let deadline = tokio::time::Instant::now() + PEEK_TIMEOUT;
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            return Ok((DetectedL7Protocol::Unknown, buf));
        }
        let space = MAX_PEEK_BYTES.saturating_sub(buf.len());
        if space == 0 {
            return Ok((DetectedL7Protocol::Unknown, buf));
        }
        let max_read = space.min(chunk.len());
        let n = tokio::time::timeout(rem, stream.read(&mut chunk[..max_read]))
            .await
            .map_err(|_| anyhow!("L7 protocol peek timeout"))??;
        if n == 0 {
            return Ok((DetectedL7Protocol::Unknown, buf));
        }
        buf.extend_from_slice(&chunk[..n]);
        match probe_protocol(&buf) {
            ProtocolProbe::Matched(proto) => return Ok((proto, buf)),
            ProtocolProbe::DefinitelyUnknown => return Ok((DetectedL7Protocol::Unknown, buf)),
            ProtocolProbe::NeedMoreBytes => {}
        }
    }
}

struct ConnAudit<'a> {
    operator_id: String,
    proto: &'a str,
    host: Option<String>,
    decision: &'a str,
    reason: Option<&'a str>,
}

fn emit_conn_audit(
    audit: &AuditLogStore,
    orig: &OrigDstVal,
    orig_addr: SocketAddr,
    entry: ConnAudit<'_>,
) {
    audit.push(EbpfAuditEvent {
        ts_ms: chrono::Utc::now().timestamp_millis(),
        operator_id: entry.operator_id,
        uid: orig.uid,
        pid: orig.pid,
        comm: orig.comm_str(),
        layer: "l7".into(),
        proto: entry.proto.into(),
        dst: orig_addr.to_string(),
        host: entry.host,
        method: None,
        path: None,
        decision: entry.decision.into(),
        reason: entry.reason.map(str::to_owned),
    });
}

async fn handle_connection(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    state: Arc<SharedState>,
) -> Result<()> {
    // Anti-bypass check: only sockets transparently redirected by eBPF sockops exist in the map.
    let Some(orig) = (state.peer_resolver)(peer_addr)? else {
        tracing::warn!(%peer_addr, "rejected direct non-eBPF connection to L7 proxy");
        return Ok(());
    };
    let orig_addr = SocketAddr::new(orig.orig_ip_addr(), orig.orig_port);

    let (detected, prefix) = read_protocol(&mut stream).await?;
    let client_io = PrefixedStream::new(prefix, stream);
    match detected {
        DetectedL7Protocol::Tls(hello) => {
            handle_tls(client_io, orig, orig_addr, hello, state).await
        }
        DetectedL7Protocol::Http2PriorKnowledge => {
            let ctx = build_conn_ctx(orig, orig_addr, None, "http", &state);
            let upstream = connect_plain_upstream(orig_addr).await?;
            serve_http2(client_io, upstream, ctx).await
        }
        DetectedL7Protocol::Http1 => {
            let ctx = build_conn_ctx(orig, orig_addr, None, "http", &state);
            serve_http1(client_io, ctx, move || connect_plain_upstream(orig_addr)).await
        }
        DetectedL7Protocol::Unknown => {
            let op_id = state
                .policies
                .get(orig.uid)
                .map(|p| p.operator_id.clone())
                .unwrap_or_else(|| format!("uid-{}", orig.uid));
            emit_conn_audit(
                &state.audit,
                &orig,
                orig_addr,
                ConnAudit {
                    operator_id: op_id,
                    proto: "unknown",
                    host: None,
                    decision: "deny",
                    reason: Some("unsupported_l7_protocol"),
                },
            );
            Ok(())
        }
    }
}

fn build_conn_ctx(
    orig: OrigDstVal,
    orig_addr: SocketAddr,
    tls_sni: Option<String>,
    upstream_scheme: &'static str,
    state: &SharedState,
) -> L7ConnContext {
    L7ConnContext {
        orig,
        orig_addr,
        tls_sni,
        upstream_scheme,
        verify_dns_binding: state.verify_dns_binding,
        dns_overrides: Arc::clone(&state.dns_overrides),
        policies: Arc::clone(&state.policies),
        audit: Arc::clone(&state.audit),
        upstream_pool: Arc::clone(&state.upstream_pool),
    }
}

async fn handle_tls<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut client_stream: S,
    orig: OrigDstVal,
    orig_addr: SocketAddr,
    hello: TlsClientHello,
    state: Arc<SharedState>,
) -> Result<()> {
    let Some(policy) = state.policies.get(orig.uid) else {
        emit_conn_audit(
            &state.audit,
            &orig,
            orig_addr,
            ConnAudit {
                operator_id: format!("uid-{}", orig.uid),
                proto: "tls",
                host: hello.sni.clone(),
                decision: "deny",
                reason: Some("no_l7_policy"),
            },
        );
        return Ok(());
    };

    let decision = evaluate_tls_sni(&policy, hello.sni.as_deref());
    let sni = match decision {
        TlsSniDecision::Deny(reason) => {
            emit_conn_audit(
                &state.audit,
                &orig,
                orig_addr,
                ConnAudit {
                    operator_id: policy.operator_id.clone(),
                    proto: "tls",
                    host: hello.sni.clone(),
                    decision: "deny",
                    reason: Some(reason),
                },
            );
            return Ok(());
        }
        TlsSniDecision::AllowPassthrough | TlsSniDecision::TerminateMitm => {
            normalize_host(hello.sni.as_deref().unwrap_or_default())
                .ok_or_else(|| anyhow!("missing normalized SNI"))?
        }
    };

    if state.verify_dns_binding
        && !verify_host_dns_binding(&sni, orig_addr.ip(), &state.dns_overrides).await
    {
        emit_conn_audit(
            &state.audit,
            &orig,
            orig_addr,
            ConnAudit {
                operator_id: policy.operator_id.clone(),
                proto: "tls",
                host: Some(sni),
                decision: "deny",
                reason: Some("sni_dns_ip_mismatch"),
            },
        );
        return Ok(());
    }

    if decision == TlsSniDecision::AllowPassthrough {
        emit_conn_audit(
            &state.audit,
            &orig,
            orig_addr,
            ConnAudit {
                operator_id: policy.operator_id.clone(),
                proto: "tls",
                host: Some(sni),
                decision: "allow",
                reason: Some("sni_only_passthrough"),
            },
        );
        let mut upstream = connect_plain_upstream(orig_addr).await?;
        let _ = tokio::io::copy_bidirectional(&mut client_stream, &mut upstream).await;
        return Ok(());
    }

    // MitmL7: terminate client TLS with Operator CA and inspect HTTP/1.1 or HTTP/2 inside!
    let client_wants_h2 = hello.alpn.iter().any(|p| p == "h2");
    let alpn_offer = if client_wants_h2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    let server_cfg = state.ca.server_config_for_sni(&sni, alpn_offer.clone())?;
    let tls_client = TlsAcceptor::from(server_cfg).accept(client_stream).await?;
    let negotiated_h2 = tls_client.get_ref().1.alpn_protocol() == Some(b"h2".as_slice());

    let ctx = build_conn_ctx(orig, orig_addr, Some(sni.clone()), "https", &state);

    if negotiated_h2 {
        let up_cfg = state.upstream_tls_config(true)?;
        let server_name = ServerName::try_from(sni)?;
        let tcp = connect_plain_upstream(orig_addr).await?;
        let tls_up = TlsConnector::from(up_cfg).connect(server_name, tcp).await?;
        serve_http2(tls_client, tls_up, ctx).await
    } else {
        let up_cfg = state.upstream_tls_config(false)?;
        serve_http1(tls_client, ctx, move || {
            let up_cfg = Arc::clone(&up_cfg);
            let sni = sni.clone();
            async move {
                let server_name = ServerName::try_from(sni)?;
                let tcp = connect_plain_upstream(orig_addr).await?;
                let tls_up = TlsConnector::from(up_cfg).connect(server_name, tcp).await?;
                Ok(tls_up)
            }
        })
        .await
    }
}

#![cfg(target_os = "linux")]

use bytes::Bytes;
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use opencoder_core::fleet::{L7HttpRule, L7Proto, TlsInspectMode};
use opencoder_ebpf_net::abi::OrigDstVal;
use opencoder_ebpf_net::{
    AuditLogStore, L7PolicyStore, L7ProxyServer, L7ServerConfig, MitmCaAuthority, OperatorL7Policy,
    OrigDstResolver, UpstreamPool, UpstreamPoolStats,
};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::{TlsAcceptor, TlsConnector};

const TEST_UID: u32 = 42424;

fn make_orig(addr: SocketAddr) -> OrigDstVal {
    let IpAddr::V4(v4) = addr.ip() else {
        unreachable!()
    };
    OrigDstVal {
        uid: TEST_UID,
        pid: 9999,
        family: 4,
        _pad: 0,
        orig_port: addr.port(),
        orig_ip: [u32::from_ne_bytes(v4.octets()), 0, 0, 0],
        sock_cookie: 0,
        comm: [0; 16],
    }
}

async fn start_counting_http1_upstream() -> (SocketAddr, Arc<AtomicUsize>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_bg = Arc::clone(&accepts);
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            let conn_idx = accepts_bg.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| async move {
                    let body = format!("ok conn={conn_idx} path={}", req.uri().path());
                    Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(body))))
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .keep_alive(true)
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (addr, accepts, handle)
}

async fn start_counting_https_upstream(
    sans: &[&str],
    allow_resumption: bool,
) -> (SocketAddr, String, Arc<AtomicUsize>, JoinHandle<()>) {
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().unwrap();
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let ca_pem = ca_cert.pem();

    let leaf_params =
        CertificateParams::new(sans.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>()).unwrap();
    let leaf_key = KeyPair::generate().unwrap();
    let leaf_cert = leaf_params.signed_by(&leaf_key, &ca_cert, &ca_key).unwrap();

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut server_cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![
                CertificateDer::from(leaf_cert.der().to_vec()),
                CertificateDer::from(ca_cert.der().to_vec()),
            ],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der())),
        )
        .unwrap();
    server_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    if !allow_resumption {
        server_cfg.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        server_cfg.send_tls13_tickets = 0;
    }
    let acceptor = TlsAcceptor::from(Arc::new(server_cfg));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_bg = Arc::clone(&accepts);
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            let conn_idx = accepts_bg.fetch_add(1, Ordering::SeqCst);
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(stream).await else {
                    return;
                };
                let svc = service_fn(move |req: Request<Incoming>| async move {
                    let body = format!("tls-ok conn={conn_idx} path={}", req.uri().path());
                    Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(body))))
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .keep_alive(true)
                    .serve_connection(TokioIo::new(tls), svc)
                    .await;
            });
        }
    });
    (addr, ca_pem, accepts, handle)
}

fn build_client_tls_config(ca_pem: &str) -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    let mut cursor = std::io::Cursor::new(ca_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut cursor) {
        roots.add(cert.unwrap()).unwrap();
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(cfg)
}

async fn start_proxy_with_resolver(
    resolver: OrigDstResolver,
    hosts: &[&str],
    upstream_ca_pems: Vec<String>,
    pool: Arc<UpstreamPool>,
) -> (L7ProxyServer, Arc<MitmCaAuthority>) {
    let policies = Arc::new(L7PolicyStore::new());
    let rules = hosts
        .iter()
        .map(|h| L7HttpRule {
            hosts: vec![(*h).to_owned()],
            methods: vec!["GET".into()],
            path_prefixes: vec!["/ok".into()],
            protocols: vec![L7Proto::Http1],
            tls_mode: TlsInspectMode::MitmL7,
        })
        .collect();
    policies.set(
        TEST_UID,
        OperatorL7Policy {
            operator_id: "op-pool-test".into(),
            rules,
            block_private_ssrf: false,
        },
    );
    let audit = Arc::new(AuditLogStore::new(2048));
    let ca = Arc::new(MitmCaAuthority::generate("pool-test").unwrap());
    let dns_overrides: BTreeMap<String, Vec<IpAddr>> = hosts
        .iter()
        .map(|h| ((*h).to_owned(), vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]))
        .collect();
    let server = L7ProxyServer::start_with_resolver_and_pool(
        resolver,
        policies,
        audit,
        Arc::clone(&ca),
        L7ServerConfig {
            bind_v4: SocketAddr::from(([127, 0, 0, 1], 0)),
            bind_v6: None,
            verify_dns_binding: true,
            dns_overrides,
            upstream_extra_ca_pems: upstream_ca_pems,
        },
        pool,
    )
    .await
    .unwrap();
    (server, ca)
}

async fn send_get(
    sender: &mut hyper::client::conn::http1::SendRequest<Full<Bytes>>,
    host: &str,
    path: &str,
) -> (StatusCode, String) {
    sender.ready().await.unwrap();
    let req = Request::builder()
        .uri(path)
        .header("host", host)
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = sender.send_request(req).await.unwrap();
    let status = resp.status();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http1_keepalive_reuses_single_upstream_connection_for_100_requests() {
    let (up_addr, accepts, up_task) = start_counting_http1_upstream().await;
    let resolver: OrigDstResolver = Arc::new(move |_| Ok(Some(make_orig(up_addr))));
    let (proxy, _ca) = start_proxy_with_resolver(
        resolver,
        &["api.test"],
        vec![],
        Arc::new(UpstreamPool::new()),
    )
    .await;

    let stream = TcpStream::connect(("127.0.0.1", proxy.port_v4()))
        .await
        .unwrap();
    let _ = stream.set_nodelay(true);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    let drv = tokio::spawn(async move {
        let _ = conn.await;
    });

    for i in 0..100 {
        let (status, body) = send_get(&mut sender, "api.test", &format!("/ok/{i}")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("conn=0"));
    }

    let stats = proxy.upstream_pool().stats();
    assert_eq!(accepts.load(Ordering::SeqCst), 1);
    assert_eq!(stats.hits, 99);
    assert_eq!(stats.misses, 1);

    drv.abort();
    proxy.shutdown();
    up_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn upstream_premature_close_self_heals_transparently() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_bg = Arc::clone(&accepts);
    let up_task = tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let idx = accepts_bg.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                if idx == 0 {
                    let _ = s.read(&mut buf).await;
                    let _ = s
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nfirst")
                        .await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let _ = s.shutdown().await;
                } else {
                    while s.read(&mut buf).await.unwrap_or(0) > 0 {
                        let _ = s
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nhealed")
                            .await;
                    }
                }
            });
        }
    });

    let resolver: OrigDstResolver = Arc::new(move |_| Ok(Some(make_orig(up_addr))));
    let (proxy, _ca) = start_proxy_with_resolver(
        resolver,
        &["heal.test"],
        vec![],
        Arc::new(UpstreamPool::new()),
    )
    .await;
    let stream = TcpStream::connect(("127.0.0.1", proxy.port_v4()))
        .await
        .unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    let drv = tokio::spawn(async move {
        let _ = conn.await;
    });

    assert_eq!(
        send_get(&mut sender, "heal.test", "/ok/1").await,
        (StatusCode::OK, "first".into())
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        send_get(&mut sender, "heal.test", "/ok/2").await,
        (StatusCode::OK, "healed".into())
    );
    assert_eq!(accepts.load(Ordering::SeqCst), 2);
    assert!(proxy.upstream_pool().stats().stale_dropped >= 1);

    drv.abort();
    proxy.shutdown();
    up_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pool_isolates_sni_and_orig_addr_and_never_opens_upstream_on_deny() {
    let (up1, ca1, acc1, t1) =
        start_counting_https_upstream(&["alpha.test", "beta.test"], true).await;
    let (up2, ca2, acc2, t2) = start_counting_https_upstream(&["alpha.test"], true).await;
    let target_idx = Arc::new(AtomicUsize::new(0));
    let target_bg = Arc::clone(&target_idx);
    let resolver: OrigDstResolver = Arc::new(move |_| {
        let addr = if target_bg.load(Ordering::SeqCst) == 0 {
            up1
        } else {
            up2
        };
        Ok(Some(make_orig(addr)))
    });
    let (proxy, mitm_ca) = start_proxy_with_resolver(
        resolver,
        &["alpha.test", "beta.test"],
        vec![ca1, ca2],
        Arc::new(UpstreamPool::new()),
    )
    .await;
    let client_tls = build_client_tls_config(mitm_ca.ca_cert_pem());

    for (target, host, exp1, exp2) in [
        (0usize, "alpha.test", 1usize, 0usize),
        (0, "beta.test", 2, 0),
        (0, "alpha.test", 2, 0),
        (1, "alpha.test", 2, 1),
        (1, "alpha.test", 2, 1),
    ] {
        target_idx.store(target, Ordering::SeqCst);
        let tcp = TcpStream::connect(("127.0.0.1", proxy.port_v4()))
            .await
            .unwrap();
        let tls = TlsConnector::from(Arc::clone(&client_tls))
            .connect(ServerName::try_from(host.to_owned()).unwrap(), tcp)
            .await
            .unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .unwrap();
        let drv = tokio::spawn(async move {
            let _ = conn.await;
        });

        assert_eq!(
            send_get(&mut sender, host, "/forbidden").await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send_get(&mut sender, host, "/ok/item").await.0,
            StatusCode::OK
        );
        assert_eq!(acc1.load(Ordering::SeqCst), exp1);
        assert_eq!(acc2.load(Ordering::SeqCst), exp2);
        drv.abort();
    }

    proxy.shutdown();
    t1.abort();
    t2.abort();
}

async fn run_tls_loopback_bench(
    n: usize,
    pooled: bool,
    allow_resumption: bool,
) -> (f64, usize, UpstreamPoolStats) {
    let (up_addr, up_ca_pem, accepts, up_task) =
        start_counting_https_upstream(&["bench.test"], allow_resumption).await;
    let pool = Arc::new(if pooled {
        UpstreamPool::new()
    } else {
        UpstreamPool::disabled()
    });
    let resolver: OrigDstResolver = Arc::new(move |_| Ok(Some(make_orig(up_addr))));
    let (proxy, mitm_ca) =
        start_proxy_with_resolver(resolver, &["bench.test"], vec![up_ca_pem], pool).await;
    let client_tls = build_client_tls_config(mitm_ca.ca_cert_pem());

    let tcp = TcpStream::connect(("127.0.0.1", proxy.port_v4()))
        .await
        .unwrap();
    let _ = tcp.set_nodelay(true);
    let tls = TlsConnector::from(client_tls)
        .connect(ServerName::try_from("bench.test".to_owned()).unwrap(), tcp)
        .await
        .unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    let drv = tokio::spawn(async move {
        let _ = conn.await;
    });

    let t0 = Instant::now();
    for i in 0..n {
        let (status, _) = send_get(&mut sender, "bench.test", &format!("/ok/{i}")).await;
        assert_eq!(status, StatusCode::OK);
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let total_accepts = accepts.load(Ordering::SeqCst);
    let stats = proxy.upstream_pool().stats();

    drv.abort();
    proxy.shutdown();
    up_task.abort();
    (elapsed_ms, total_accepts, stats)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tls_loopback_500_requests_ab_benchmark() {
    const N: usize = 500;
    let (full_before_ms, full_before_accepts, _) = run_tls_loopback_bench(N, false, false).await;
    let (resumed_before_ms, resumed_before_accepts, before_stats) =
        run_tls_loopback_bench(N, false, true).await;
    let (after_ms, after_accepts, after_stats) = run_tls_loopback_bench(N, true, false).await;

    let speedup_full = full_before_ms / after_ms.max(1e-6);
    let speedup_resumed = resumed_before_ms / after_ms.max(1e-6);
    let full_before_qps = (N as f64) / (full_before_ms / 1000.0);
    let after_qps = (N as f64) / (after_ms / 1000.0);

    eprintln!(
        "[05-1 TLS 500-req A/B] full_tls={full_before_ms:.2}ms (accepts={full_before_accepts}, qps={full_before_qps:.1}), resumed_tls={resumed_before_ms:.2}ms -> pooled={after_ms:.2}ms (accepts={after_accepts}, qps={after_qps:.1}), speedup_full={speedup_full:.2}x, speedup_resumed={speedup_resumed:.2}x"
    );

    assert_eq!(full_before_accepts, N);
    assert_eq!(resumed_before_accepts, N);
    assert_eq!(after_accepts, 1);
    assert_eq!(after_stats.hits, (N - 1) as u64);
    assert_eq!(after_stats.misses, 1);

    if let Ok(out_path) = std::env::var("OPENCODER_EBPF_POOL_OUT") {
        let json = format!(
            "{{\n  \"requests\": {N},\n  \"before_full_tls_ms\": {full_before_ms:.3},\n  \"before_resumed_tls_ms\": {resumed_before_ms:.3},\n  \"after_pooled_ms\": {after_ms:.3},\n  \"before_full_tls_avg_us\": {:.3},\n  \"after_pooled_avg_us\": {:.3},\n  \"before_full_tls_qps\": {full_before_qps:.2},\n  \"after_pooled_qps\": {after_qps:.2},\n  \"speedup_vs_full_tls\": {speedup_full:.2},\n  \"speedup_vs_resumed_tls\": {speedup_resumed:.2},\n  \"before_upstream_accepts\": {full_before_accepts},\n  \"after_upstream_accepts\": {after_accepts},\n  \"before_pool_misses\": {},\n  \"after_pool_hits\": {},\n  \"after_pool_misses\": {},\n  \"after_pool_evictions\": {},\n  \"after_pool_stale_dropped\": {}\n}}\n",
            (full_before_ms * 1000.0) / (N as f64),
            (after_ms * 1000.0) / (N as f64),
            before_stats.misses,
            after_stats.hits,
            after_stats.misses,
            after_stats.evictions,
            after_stats.stale_dropped,
        );
        std::fs::write(&out_path, json).expect("write benchmark json");
    }
}

use crate::l7::mitm_ca::MitmCaAuthority;
use crate::l7::policy::{
    evaluate_l7_http, evaluate_tls_sni, host_matches_pattern, path_matches_prefix, L7HttpDecision,
    OperatorL7Policy, TlsSniDecision,
};
use crate::l7::tls_parse::{detect_protocol, parse_tls_client_hello, DetectedL7Protocol};
use opencoder_core::fleet::{L7HttpRule, L7Proto, TlsInspectMode};

/// Construct a minimal valid RFC 5246/8446 TLS ClientHello carrying SNI & ALPN extensions.
fn synthetic_client_hello(sni: Option<&str>, alpn: &[&str]) -> Vec<u8> {
    let mut exts = Vec::new();
    if let Some(host) = sni {
        let h = host.as_bytes();
        let entry_len = 1 + 2 + h.len();
        let mut sni_data = Vec::new();
        sni_data.extend_from_slice(&(entry_len as u16).to_be_bytes());
        sni_data.push(0x00); // host_name
        sni_data.extend_from_slice(&(h.len() as u16).to_be_bytes());
        sni_data.extend_from_slice(h);
        exts.extend_from_slice(&0x0000u16.to_be_bytes());
        exts.extend_from_slice(&(sni_data.len() as u16).to_be_bytes());
        exts.extend_from_slice(&sni_data);
    }
    if !alpn.is_empty() {
        let mut list = Vec::new();
        for p in alpn {
            list.push(p.len() as u8);
            list.extend_from_slice(p.as_bytes());
        }
        let mut alpn_data = Vec::new();
        alpn_data.extend_from_slice(&(list.len() as u16).to_be_bytes());
        alpn_data.extend_from_slice(&list);
        exts.extend_from_slice(&0x0010u16.to_be_bytes());
        exts.extend_from_slice(&(alpn_data.len() as u16).to_be_bytes());
        exts.extend_from_slice(&alpn_data);
    }

    let mut ch = Vec::new();
    ch.extend_from_slice(&[0x03, 0x03]); // TLS 1.2 legacy version
    ch.extend_from_slice(&[0x42; 32]); // random
    ch.push(0x00); // empty session id
    ch.extend_from_slice(&2u16.to_be_bytes()); // cipher suites len
    ch.extend_from_slice(&[0x13, 0x01]); // TLS_AES_128_GCM_SHA256
    ch.push(0x01); // compression methods len
    ch.push(0x00); // null compression
    ch.extend_from_slice(&(exts.len() as u16).to_be_bytes());
    ch.extend_from_slice(&exts);

    let mut hs = Vec::new();
    hs.push(0x01); // ClientHello
    let len = ch.len();
    hs.push(((len >> 16) & 0xff) as u8);
    hs.push(((len >> 8) & 0xff) as u8);
    hs.push((len & 0xff) as u8);
    hs.extend_from_slice(&ch);

    let mut rec = Vec::new();
    rec.push(0x16); // Handshake
    rec.extend_from_slice(&[0x03, 0x01]); // record version
    rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
    rec.extend_from_slice(&hs);
    rec
}

#[test]
fn parses_tls_client_hello_sni_and_alpn_and_detects_h2c_and_http1() {
    let raw = synthetic_client_hello(Some("API.GitHub.com"), &["h2", "http/1.1"]);
    assert_eq!(parse_tls_client_hello(&raw[..10]).unwrap(), None);
    let parsed = parse_tls_client_hello(&raw).unwrap().unwrap();
    assert_eq!(parsed.sni.as_deref(), Some("api.github.com"));
    assert_eq!(parsed.alpn, vec!["h2", "http/1.1"]);

    assert_eq!(
        detect_protocol(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"),
        Some(DetectedL7Protocol::Http2PriorKnowledge)
    );
    assert_eq!(
        detect_protocol(b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n"),
        Some(DetectedL7Protocol::Http1)
    );
    assert_eq!(
        detect_protocol(b"\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09"),
        Some(DetectedL7Protocol::Unknown)
    );
}

#[test]
fn evaluates_http1_http2_grpc_wildcard_hosts_traversal_and_domain_fronting() {
    let policy = OperatorL7Policy {
        operator_id: "op-alice".into(),
        block_private_ssrf: true,
        rules: vec![
            L7HttpRule {
                hosts: vec!["api.example.com".into(), "*.svc.example.com".into()],
                methods: vec!["GET".into()],
                path_prefixes: vec!["/v1/data".into()],
                protocols: vec![L7Proto::Http1, L7Proto::Http2],
                tls_mode: TlsInspectMode::MitmL7,
            },
            L7HttpRule {
                hosts: vec!["grpc.example.com".into()],
                methods: vec!["POST".into()],
                path_prefixes: vec!["/acme.v1.Reader/".into()],
                protocols: vec![L7Proto::Grpc],
                tls_mode: TlsInspectMode::SniOnly,
            },
        ],
    };

    assert!(host_matches_pattern(
        "foo.svc.example.com",
        "*.svc.example.com"
    ));
    assert!(!host_matches_pattern(
        "svc.example.com",
        "*.svc.example.com"
    ));
    assert!(path_matches_prefix("/v1/data/items?limit=10", "/v1/data"));
    assert!(!path_matches_prefix("/v1/datav2", "/v1/data"));
    assert!(!path_matches_prefix("/v1/data/../admin", "/v1/data"));

    // Allowed HTTP/1.1 & HTTP/2
    assert_eq!(
        evaluate_l7_http(
            &policy,
            L7Proto::Http1,
            Some("api.example.com:80"),
            "GET",
            "/v1/data/users",
            None,
        ),
        L7HttpDecision::Allow
    );
    assert_eq!(
        evaluate_l7_http(
            &policy,
            L7Proto::Http2,
            Some("a.svc.example.com"),
            "GET",
            "/v1/data",
            Some("a.svc.example.com"),
        ),
        L7HttpDecision::Allow
    );

    // Denied: method, path, traversal, raw IP, domain fronting (SNI != Host)
    assert_eq!(
        evaluate_l7_http(
            &policy,
            L7Proto::Http1,
            Some("api.example.com"),
            "POST",
            "/v1/data",
            None
        ),
        L7HttpDecision::Deny("method_not_allowed")
    );
    assert_eq!(
        evaluate_l7_http(
            &policy,
            L7Proto::Http1,
            Some("api.example.com"),
            "GET",
            "/admin",
            None
        ),
        L7HttpDecision::Deny("path_not_allowed")
    );
    assert_eq!(
        evaluate_l7_http(
            &policy,
            L7Proto::Http1,
            Some("127.0.0.2:80"),
            "GET",
            "/v1/data",
            None
        ),
        L7HttpDecision::Deny("raw_ip_host_denied")
    );
    assert_eq!(
        evaluate_l7_http(
            &policy,
            L7Proto::Http2,
            Some("evil.example.com"),
            "GET",
            "/v1/data",
            Some("api.example.com"),
        ),
        L7HttpDecision::Deny("sni_host_mismatch")
    );

    // gRPC service/method allow vs deny
    assert_eq!(
        evaluate_l7_http(
            &policy,
            L7Proto::Grpc,
            Some("grpc.example.com"),
            "POST",
            "/acme.v1.Reader/GetItem",
            None,
        ),
        L7HttpDecision::Allow
    );
    assert_eq!(
        evaluate_l7_http(
            &policy,
            L7Proto::Grpc,
            Some("grpc.example.com"),
            "POST",
            "/acme.v1.Admin/DropAll",
            None,
        ),
        L7HttpDecision::Deny("path_not_allowed")
    );

    // TLS SNI decisions
    assert_eq!(
        evaluate_tls_sni(&policy, Some("api.example.com")),
        TlsSniDecision::TerminateMitm
    );
    assert_eq!(
        evaluate_tls_sni(&policy, Some("grpc.example.com")),
        TlsSniDecision::AllowPassthrough
    );
    assert_eq!(
        evaluate_tls_sni(&policy, None),
        TlsSniDecision::Deny("missing_tls_sni")
    );
    assert_eq!(
        evaluate_tls_sni(&policy, Some("93.184.216.34")),
        TlsSniDecision::Deny("raw_ip_sni_denied")
    );
    assert_eq!(
        evaluate_tls_sni(&policy, Some("evil.com")),
        TlsSniDecision::Deny("sni_host_not_allowed")
    );
}

#[test]
fn mitm_ca_generates_isolated_ca_and_dynamic_sni_server_config() {
    let ca = MitmCaAuthority::generate("op-test").unwrap();
    assert!(ca.ca_cert_pem().contains("BEGIN CERTIFICATE"));
    let cfg = ca
        .server_config_for_sni(
            "api.example.com",
            vec![b"h2".to_vec(), b"http/1.1".to_vec()],
        )
        .unwrap();
    assert_eq!(cfg.alpn_protocols.len(), 2);
}

#[test]
fn probe_protocol_fails_fast_on_short_unknown_and_handles_partial_prefixes() {
    use crate::l7::tls_parse::{probe_protocol, ProtocolProbe};

    // Short binary greetings (<8 bytes) must be rejected immediately, not spun on.
    assert_eq!(
        probe_protocol(b"\x05\x01\x00"),
        ProtocolProbe::DefinitelyUnknown
    );
    assert_eq!(
        probe_protocol(b"PING\r\n"),
        ProtocolProbe::DefinitelyUnknown
    );
    assert_eq!(
        probe_protocol(b"\x16\x99"),
        ProtocolProbe::DefinitelyUnknown
    );

    // Genuine partial prefixes keep waiting for more bytes.
    assert_eq!(probe_protocol(b"GE"), ProtocolProbe::NeedMoreBytes);
    assert_eq!(
        probe_protocol(b"PRI * HTTP/2"),
        ProtocolProbe::NeedMoreBytes
    );
    let raw = synthetic_client_hello(Some("api.example.com"), &["http/1.1"]);
    assert_eq!(probe_protocol(&raw[..3]), ProtocolProbe::NeedMoreBytes);
    assert_eq!(probe_protocol(&raw[..12]), ProtocolProbe::NeedMoreBytes);
    assert!(matches!(
        probe_protocol(&raw),
        ProtocolProbe::Matched(DetectedL7Protocol::Tls(_))
    ));
}

#[test]
fn sanitize_rejects_duplicate_or_conflicting_hosts_and_strips_hop_by_hop() {
    use crate::l7::sanitize::{strip_hop_by_hop_headers, validate_and_extract_host};
    use http::{HeaderMap, HeaderValue, Request};

    let dup_req = Request::builder()
        .uri("/v1/data")
        .header("host", "a.example.com")
        .header("host", "b.example.com")
        .body(())
        .unwrap();
    assert_eq!(
        validate_and_extract_host(&dup_req),
        Err("multiple_host_headers")
    );

    let conflict_req = Request::builder()
        .uri("http://a.example.com/v1/data")
        .header("host", "evil.example.com")
        .body(())
        .unwrap();
    assert_eq!(
        validate_and_extract_host(&conflict_req),
        Err("conflicting_host_authority")
    );

    let ok_req = Request::builder()
        .uri("http://API.example.com:80/v1/data")
        .header("host", "api.example.com:80")
        .body(())
        .unwrap();
    assert_eq!(
        validate_and_extract_host(&ok_req).unwrap().as_deref(),
        Some("API.example.com:80")
    );

    let mut headers = HeaderMap::new();
    headers.insert(
        "connection",
        HeaderValue::from_static("keep-alive, x-hop-secret, te"),
    );
    headers.insert("keep-alive", HeaderValue::from_static("timeout=5"));
    headers.insert("proxy-connection", HeaderValue::from_static("keep-alive"));
    headers.insert("upgrade", HeaderValue::from_static("h2c"));
    headers.insert("x-hop-secret", HeaderValue::from_static("drop-me"));
    headers.insert("te", HeaderValue::from_static("trailers"));
    headers.insert("x-keep", HeaderValue::from_static("ok"));

    let mut h1 = headers.clone();
    strip_hop_by_hop_headers(&mut h1, false);
    assert!(!h1.contains_key("connection"));
    assert!(!h1.contains_key("keep-alive"));
    assert!(!h1.contains_key("proxy-connection"));
    assert!(!h1.contains_key("upgrade"));
    assert!(!h1.contains_key("x-hop-secret"));
    assert!(!h1.contains_key("te"));
    assert_eq!(h1.get("x-keep").unwrap(), "ok");

    let mut grpc = headers;
    strip_hop_by_hop_headers(&mut grpc, true);
    assert_eq!(grpc.get("te").unwrap(), "trailers");
    assert!(!grpc.contains_key("x-hop-secret"));
    assert_eq!(grpc.get("x-keep").unwrap(), "ok");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn server_rejects_short_unknown_binary_protocol_fast_and_strips_http1_hop_headers() {
    use crate::abi::OrigDstVal;
    use crate::l7::policy::{AuditLogStore, L7PolicyStore};
    use crate::l7::server::{L7ProxyServer, L7ServerConfig, OrigDstResolver};
    use std::collections::BTreeMap;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::sync::Arc;
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    // Start a tiny upstream TCP server that echoes received request headers.
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        let (mut sock, _) = upstream_listener.accept().await.unwrap();
        let mut req_buf = vec![0u8; 4096];
        let n = sock.read(&mut req_buf).await.unwrap();
        let captured = String::from_utf8_lossy(&req_buf[..n]).into_owned();
        let body = format!("CAPTURED:\n{captured}");
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
    });

    let policies = Arc::new(L7PolicyStore::new());
    policies.set(
        4242,
        OperatorL7Policy {
            operator_id: "op-l7-test".into(),
            block_private_ssrf: false,
            rules: vec![L7HttpRule {
                hosts: vec!["api.example.test".into()],
                methods: vec!["GET".into()],
                path_prefixes: vec!["/v1/".into()],
                protocols: vec![L7Proto::Http1],
                tls_mode: TlsInspectMode::MitmL7,
            }],
        },
    );
    let audit = Arc::new(AuditLogStore::new(64));
    let ca = Arc::new(MitmCaAuthority::generate("op-l7-test").unwrap());

    let orig_port = upstream_addr.port();
    let resolver: OrigDstResolver = Arc::new(move |_| {
        Ok(Some(OrigDstVal {
            uid: 4242,
            pid: 9999,
            family: 4,
            _pad: 0,
            orig_port,
            orig_ip: [u32::from_ne_bytes([127, 0, 0, 1]), 0, 0, 0],
            sock_cookie: 0,
            comm: [0; 16],
        }))
    });

    let mut dns_overrides = BTreeMap::new();
    dns_overrides.insert(
        "api.example.test".into(),
        vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
    );
    let server = L7ProxyServer::start_with_resolver(
        resolver,
        policies,
        Arc::clone(&audit),
        ca,
        L7ServerConfig {
            bind_v4: SocketAddr::from(([127, 0, 0, 1], 0)),
            bind_v6: None,
            verify_dns_binding: true,
            dns_overrides,
            upstream_extra_ca_pems: vec![],
        },
    )
    .await
    .unwrap();
    let proxy_addr = SocketAddr::from(([127, 0, 0, 1], server.port_v4()));

    // 1. Short unknown binary protocol must be rejected in << 20ms (no 5s spin).
    let start = Instant::now();
    let mut bad = TcpStream::connect(proxy_addr).await.unwrap();
    bad.write_all(b"\x05\x01\x00").await.unwrap();
    let mut sink = [0u8; 64];
    let n = bad.read(&mut sink).await.unwrap();
    let elapsed = start.elapsed();
    assert_eq!(n, 0, "unknown binary stream must be closed immediately");
    assert!(
        elapsed.as_millis() < 20,
        "unknown binary rejection took too long: {elapsed:?}"
    );
    assert!(
        audit
            .recent(None, 64)
            .iter()
            .any(|e| e.reason.as_deref() == Some("unsupported_l7_protocol")),
        "expected unsupported_l7_protocol audit entry"
    );

    // 2. Fragmented HTTP/1.1 request must succeed and strip hop-by-hop headers.
    let mut good = TcpStream::connect(proxy_addr).await.unwrap();
    good.write_all(b"GE").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    good.write_all(
        b"T /v1/ping HTTP/1.1\r\nHost: api.example.test\r\nProxy-Connection: keep-alive\r\nConnection: keep-alive, x-smuggle-hop\r\nX-Smuggle-Hop: bad\r\nX-Safe: yes\r\n\r\n",
    )
    .await
    .unwrap();
    let mut resp = Vec::new();
    let _ = good.read_to_end(&mut resp).await.unwrap();
    let resp_text = String::from_utf8_lossy(&resp);
    assert!(resp_text.contains("200 OK"), "{resp_text}");
    assert!(
        resp_text.contains("X-Safe: yes") || resp_text.contains("x-safe: yes"),
        "{resp_text}"
    );
    assert!(
        !resp_text.to_ascii_lowercase().contains("proxy-connection"),
        "{resp_text}"
    );
    assert!(
        !resp_text.to_ascii_lowercase().contains("x-smuggle-hop"),
        "{resp_text}"
    );

    upstream_task.await.unwrap();
    server.shutdown();
}

#[tokio::test]
async fn upstream_pool_enforces_per_key_global_caps_and_idle_ttl() {
    use crate::l7::http_handler::ProxyBody;
    use crate::l7::upstream_pool::{PoolKey, UpstreamPool};
    use hyper_util::rt::TokioIo;
    use std::net::SocketAddr;
    use std::time::Duration;

    async fn make_sender() -> (
        hyper::client::conn::http1::SendRequest<ProxyBody>,
        tokio::io::DuplexStream,
        tokio::task::JoinHandle<()>,
    ) {
        let (client, server) = tokio::io::duplex(4096);
        let (sender, conn) =
            hyper::client::conn::http1::handshake::<_, ProxyBody>(TokioIo::new(client))
                .await
                .unwrap();
        let drv = tokio::spawn(async move {
            let _ = conn.await;
        });
        (sender, server, drv)
    }

    let pool = UpstreamPool::with_limits(2, 3, Duration::from_millis(40));
    let k1 = PoolKey::new(SocketAddr::from(([127, 0, 0, 1], 8081)), None);
    let k2 = PoolKey::new(
        SocketAddr::from(([127, 0, 0, 1], 8082)),
        Some("a.test".into()),
    );

    let (s1, _p1, d1) = make_sender().await;
    let (s2, _p2, d2) = make_sender().await;
    let (s3, _p3, d3) = make_sender().await;
    let (s4, _p4, d4) = make_sender().await;
    let (s5, _p5, d5) = make_sender().await;

    pool.checkin(k1.clone(), s1);
    pool.checkin(k1.clone(), s2);
    pool.checkin(k1.clone(), s3); // evicts oldest in k1 (per-key cap = 2)
    assert_eq!(pool.stats().total_idle, 2);
    assert_eq!(pool.stats().evictions, 1);

    pool.checkin(k2.clone(), s4);
    assert_eq!(pool.stats().total_idle, 3);
    pool.checkin(k2.clone(), s5); // evicts globally oldest (global cap = 3)
    assert_eq!(pool.stats().total_idle, 3);
    assert_eq!(pool.stats().evictions, 2);

    // Wait past idle TTL (40ms): checkout_ready drops expired entries cleanly.
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(pool.checkout_ready(&k1).await.is_none());
    assert!(pool.checkout_ready(&k2).await.is_none());
    assert_eq!(pool.stats().total_idle, 0);
    assert!(pool.stats().stale_dropped >= 3);

    for d in [d1, d2, d3, d4, d5] {
        d.abort();
    }
}

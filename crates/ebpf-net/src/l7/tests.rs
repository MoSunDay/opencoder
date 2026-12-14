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

//! Real Linux kernel eBPF transparent L7 redirection integration test (04-2):
//! ZERO `HTTP_PROXY` env vars, ZERO `iptables`!
//! Verifies HTTP/1.1, multiplexed HTTP/2 (`h2c`), gRPC, HTTPS `SniOnly`,
//! HTTPS `MitmL7` (HTTP/2 `h2` + anti-domain-fronting), raw IP denial,
//! direct bypass denial, and unified L4+L7 audit events on `node04`.
#![cfg(target_os = "linux")]

mod support;

use opencoder_core::fleet::{
    EgressPolicy, L4EgressRule, L4Proto, L7HttpRule, L7Proto, TlsInspectMode,
};
use opencoder_ebpf_net::abi::{AUDIT_ACTION_REDIRECT, AUDIT_REASON_L7_REDIRECT};
use opencoder_ebpf_net::{
    probe_ebpf_environment, AuditLogStore, CompileOptions, EbpfNetEngine, L7PolicyStore,
    L7ProxyServer, L7ServerConfig, MitmCaAuthority, OperatorL7Policy,
};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use support::{
    run_curl_in_cgroup, start_h2c_upstream, start_http1_upstream, start_https_upstream,
    write_readable_pem, TestCgroup,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TEST_L7_UID: u32 = 59911;

fn out_str(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn l7_test_rules() -> Vec<L7HttpRule> {
    vec![
        L7HttpRule {
            hosts: vec!["api.example.com".into()],
            methods: vec!["GET".into()],
            path_prefixes: vec!["/api/allowed".into()],
            protocols: vec![L7Proto::Http1, L7Proto::Http2],
            tls_mode: TlsInspectMode::SniOnly,
        },
        L7HttpRule {
            hosts: vec!["grpc.example.com".into()],
            methods: vec!["POST".into()],
            path_prefixes: vec!["/acme.v1.Reader/".into()],
            protocols: vec![L7Proto::Grpc],
            tls_mode: TlsInspectMode::SniOnly,
        },
        L7HttpRule {
            hosts: vec!["sni.example.com".into()],
            methods: vec![],
            path_prefixes: vec![],
            protocols: vec![L7Proto::Http1, L7Proto::Http2],
            tls_mode: TlsInspectMode::SniOnly,
        },
        L7HttpRule {
            hosts: vec!["mitm.example.com".into()],
            methods: vec!["GET".into()],
            path_prefixes: vec!["/api/allowed".into()],
            protocols: vec![L7Proto::Http1, L7Proto::Http2],
            tls_mode: TlsInspectMode::MitmL7,
        },
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ebpf_transparent_l7_enforces_http1_http2_h2c_grpc_sni_and_mitm_without_proxy_env() {
    let report = probe_ebpf_environment(Path::new("/sys/fs/cgroup"));
    if !report.is_ready() {
        eprintln!("skipping real eBPF L7 test: {:?}", report.error);
        return;
    }

    let (h1_port, h1_task) = start_http1_upstream().await;
    let (h2c_port, h2c_task) = start_h2c_upstream().await;
    let (tls_port, upstream_ca_pem, tls_task) =
        start_https_upstream(&["sni.example.com", "mitm.example.com", "evil.example.com"]).await;

    let cgroup = TestCgroup::create("opencoder-l7-test");
    let mut engine = EbpfNetEngine::attach(&cgroup.path, CompileOptions::default())
        .expect("attach 9 CO-RE eBPF hooks");

    let policies = Arc::new(L7PolicyStore::new());
    let audit = Arc::new(AuditLogStore::new(1024));
    let mitm_ca = Arc::new(MitmCaAuthority::generate("op-l7-test").unwrap());

    let test_ip = vec![IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2))];
    let dns_overrides: BTreeMap<String, Vec<IpAddr>> = [
        "api.example.com",
        "grpc.example.com",
        "sni.example.com",
        "mitm.example.com",
        "evil.example.com",
    ]
    .into_iter()
    .map(|h| (h.to_owned(), test_ip.clone()))
    .collect();

    let server = L7ProxyServer::start(
        engine.peer_orig_dst_lookup(),
        Arc::clone(&policies),
        Arc::clone(&audit),
        Arc::clone(&mitm_ca),
        L7ServerConfig {
            bind_v4: SocketAddr::from(([127, 0, 0, 1], 0)),
            bind_v6: None,
            verify_dns_binding: true,
            dns_overrides,
            upstream_extra_ca_pems: vec![upstream_ca_pem.clone()],
        },
    )
    .await
    .expect("start L7ProxyServer");

    engine.set_compile_options(CompileOptions {
        allow_loopback_in_deny_all: true,
        l7_redirect_port: server.port_v4(),
        l7_redirect_port6: 0,
        audit_allow: true,
    });
    engine.set_l7_ports(&[h1_port, h2c_port, tls_port]).unwrap();

    let l7_rules = l7_test_rules();
    policies.set(
        TEST_L7_UID,
        OperatorL7Policy {
            operator_id: "op-l7-test".into(),
            rules: l7_rules.clone(),
            block_private_ssrf: true,
        },
    );
    let egress = EgressPolicy::Enforced {
        l4: L4EgressRule {
            cidrs: vec!["127.0.0.2/32".into()],
            ports: vec![],
            proto: L4Proto::Tcp,
            allow_dns: true,
            block_private_ssrf: true,
            block_quic: true,
        },
        l7: l7_rules,
    };
    engine.apply_policy(TEST_L7_UID, &egress).unwrap();

    let pem_dir = std::env::temp_dir().join(format!("opencoder-l7-ca-{}", ulid::Ulid::new()));
    let upstream_ca = write_readable_pem(&pem_dir, "upstream-ca.pem", &upstream_ca_pem);
    let operator_ca = write_readable_pem(&pem_dir, "operator-ca.pem", mitm_ca.ca_cert_pem());

    // A. HTTP/1.1 (no proxy env): GET allowed, POST /admin / raw-IP -> 403
    let res_h1 = format!("api.example.com:{h1_port}:127.0.0.2");
    let h1_ok = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &[
            "-sS",
            "--http1.1",
            "--resolve",
            &res_h1,
            "-w",
            "|%{http_code}",
            &format!("http://api.example.com:{h1_port}/api/allowed"),
        ],
    );
    assert_eq!(out_str(&h1_ok), "h1:/api/allowed|200");

    for extra in [
        vec![
            "-X",
            "POST",
            "--resolve",
            &res_h1,
            &format!("http://api.example.com:{h1_port}/api/allowed"),
        ],
        vec![
            "--resolve",
            &res_h1,
            &format!("http://api.example.com:{h1_port}/admin"),
        ],
        vec![&format!("http://127.0.0.2:{h1_port}/api/allowed")],
    ] {
        let mut args = vec!["-sS", "--http1.1", "-o", "/dev/null", "-w", "%{http_code}"];
        args.extend(extra);
        let out = run_curl_in_cgroup(&cgroup.path, TEST_L7_UID, &args);
        assert_eq!(out_str(&out), "403");
    }

    // B. HTTP/2 h2c multiplexed single connection: stream 1 200, stream 2 403, stream 3 200
    let res_h2c = format!("api.example.com:{h2c_port}:127.0.0.2");
    let u_ok = format!("http://api.example.com:{h2c_port}/api/allowed");
    let u_deny = format!("http://api.example.com:{h2c_port}/admin");
    let out_h2c = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &[
            "-sS",
            "--http2-prior-knowledge",
            "--resolve",
            &res_h2c,
            "-w",
            "%{http_version}:%{http_code}:%{num_connects}\n",
            "-o",
            "/dev/null",
            &u_ok,
            "-o",
            "/dev/null",
            &u_deny,
            "-o",
            "/dev/null",
            &u_ok,
        ],
    );
    assert!(out_h2c.status.success(), "{out_h2c:?}");
    let h2c_lines: Vec<&str> = std::str::from_utf8(&out_h2c.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(h2c_lines, vec!["2:200:1", "2:403:0", "2:200:0"]);

    // C. gRPC over HTTP/2 (h2c): allowed service 200, admin service 403 + grpc-status: 7
    let res_grpc = format!("grpc.example.com:{h2c_port}:127.0.0.2");
    let grpc_ok = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &[
            "-sS",
            "--http2-prior-knowledge",
            "-X",
            "POST",
            "-H",
            "content-type: application/grpc",
            "--resolve",
            &res_grpc,
            "-w",
            "|%{http_code}",
            &format!("http://grpc.example.com:{h2c_port}/acme.v1.Reader/GetItem"),
        ],
    );
    assert_eq!(out_str(&grpc_ok), "h2c:/acme.v1.Reader/GetItem|200");

    let grpc_deny = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &[
            "-sS",
            "-i",
            "--http2-prior-knowledge",
            "-X",
            "POST",
            "-H",
            "content-type: application/grpc",
            "--resolve",
            &res_grpc,
            &format!("http://grpc.example.com:{h2c_port}/acme.v1.Admin/DropAll"),
        ],
    );
    let grpc_deny_txt = String::from_utf8_lossy(&grpc_deny.stdout);
    assert!(grpc_deny_txt.contains("403"), "{grpc_deny_txt}");
    assert!(
        grpc_deny_txt
            .to_ascii_lowercase()
            .contains("grpc-status: 7"),
        "{grpc_deny_txt}"
    );

    // D. HTTPS SniOnly: allowed SNI passthrough (h2), disallowed SNI & bare IP rejected
    let res_sni = format!("sni.example.com:{tls_port}:127.0.0.2");
    let sni_ok = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &[
            "-sS",
            "--http2",
            "--cacert",
            upstream_ca.to_str().unwrap(),
            "--resolve",
            &res_sni,
            "-w",
            "|%{http_version}:%{http_code}",
            &format!("https://sni.example.com:{tls_port}/sni-ok"),
        ],
    );
    assert_eq!(out_str(&sni_ok), "tls:/sni-ok|2:200");

    let res_evil = format!("evil.example.com:{tls_port}:127.0.0.2");
    let sni_evil = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &[
            "-sS",
            "--http2",
            "--cacert",
            upstream_ca.to_str().unwrap(),
            "--resolve",
            &res_evil,
            &format!("https://evil.example.com:{tls_port}/secret"),
        ],
    );
    assert!(
        !sni_evil.status.success(),
        "evil SNI must fail TLS handshake"
    );

    let tls_raw_ip = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &["-sS", "-k", &format!("https://127.0.0.2:{tls_port}/secret")],
    );
    assert!(
        !tls_raw_ip.status.success(),
        "raw IP HTTPS without SNI must fail"
    );

    // E. HTTPS MitmL7: h2 over TLS allow/deny + anti-domain-fronting (SNI != Host)
    let res_mitm = format!("mitm.example.com:{tls_port}:127.0.0.2");
    let m_ok = format!("https://mitm.example.com:{tls_port}/api/allowed");
    let m_deny = format!("https://mitm.example.com:{tls_port}/admin");
    let out_mitm = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &[
            "-sS",
            "--http2",
            "--cacert",
            operator_ca.to_str().unwrap(),
            "--resolve",
            &res_mitm,
            "-w",
            "%{http_version}:%{http_code}:%{num_connects}\n",
            "-o",
            "/dev/null",
            &m_ok,
            "-o",
            "/dev/null",
            &m_deny,
            "-o",
            "/dev/null",
            &m_ok,
        ],
    );
    assert!(out_mitm.status.success(), "{out_mitm:?}");
    let mitm_lines: Vec<&str> = std::str::from_utf8(&out_mitm.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(mitm_lines, vec!["2:200:1", "2:403:0", "2:200:0"]);

    let fronting = run_curl_in_cgroup(
        &cgroup.path,
        TEST_L7_UID,
        &[
            "-sS",
            "--http1.1",
            "--cacert",
            operator_ca.to_str().unwrap(),
            "--resolve",
            &res_mitm,
            "-H",
            "Host: evil.example.com",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            &m_ok,
        ],
    );
    assert_eq!(out_str(&fronting), "403");

    // F. Direct connection to L7 proxy without eBPF redirect is immediately dropped
    let mut direct = tokio::net::TcpStream::connect(("127.0.0.1", server.port_v4()))
        .await
        .unwrap();
    let _ = direct
        .write_all(b"GET / HTTP/1.1\r\nHost: api.example.com\r\n\r\n")
        .await;
    let mut buf = [0u8; 64];
    assert_eq!(direct.read(&mut buf).await.unwrap_or(0), 0);

    // G. Unified L4 RingBuf redirect + L7 audit events
    let l4_events = engine.drain_audit_events().unwrap();
    assert!(
        l4_events
            .iter()
            .any(|e| e.action == AUDIT_ACTION_REDIRECT && e.reason == AUDIT_REASON_L7_REDIRECT),
        "expected kernel L7 redirect RingBuf event: {l4_events:?}"
    );
    let l7_events = audit.recent(Some("op-l7-test"), 200);
    assert!(l7_events
        .iter()
        .any(|e| e.proto == "http1" && e.decision == "allow"));
    assert!(l7_events
        .iter()
        .any(|e| e.proto == "http1" && e.reason.as_deref() == Some("raw_ip_host_denied")));
    assert!(l7_events
        .iter()
        .any(|e| e.proto == "http2" && e.decision == "allow"));
    assert!(l7_events
        .iter()
        .any(|e| e.proto == "http2" && e.reason.as_deref() == Some("path_not_allowed")));
    assert!(l7_events
        .iter()
        .any(|e| e.proto == "grpc" && e.decision == "allow"));
    assert!(l7_events
        .iter()
        .any(|e| e.proto == "grpc" && e.decision == "deny"));
    assert!(l7_events
        .iter()
        .any(|e| e.proto == "tls" && e.reason.as_deref() == Some("sni_host_not_allowed")));
    assert!(l7_events
        .iter()
        .any(|e| e.reason.as_deref() == Some("sni_host_mismatch")));

    let _ = std::fs::remove_dir_all(&pem_dir);
    server.shutdown();
    h1_task.abort();
    h2c_task.abort();
    tls_task.abort();
}

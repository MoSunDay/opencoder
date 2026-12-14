//! Comprehensive 6-scenario Linux real-host eBPF L4 + L7 security verification suite (04-4):
//! 1. L4 `DenyAll` (TCP + UDP + ICMP -> EPERM) + `tcpdump` zero-outbound-packet proof on host NIC;
//! 2. L4 `Allowlist` + SSRF (`169.254.169.254`) & QUIC (`UDP/443`) kernel interception;
//! 3. L7 HTTP/1.1 without any proxy env vars (`GET /api/allowed` 200, `POST`/`/admin` 403);
//! 4. L7 HTTP/2 (`h2` & `h2c`) true concurrent multiplexed streams on ONE TCP connection;
//! 5. L7 HTTPS TLS `SniOnly` & `MitmL7` (allowlisted SNI pass, evil SNI & raw IP & fronting deny);
//! 6. Built-in `root` Operator exemption + live O(1) hot-update + RingBuf + `bpftool` verification.
#![cfg(target_os = "linux")]

mod support;

use opencoder_core::fleet::{
    EgressPolicy, L4EgressRule, L4Proto, L7HttpRule, L7Proto, OperatorRole, OperatorSpec,
    PortRange, TlsInspectMode,
};
use opencoder_ebpf_net::{probe_ebpf_environment, EbpfRuntime, EbpfRuntimeConfig, L7ServerConfig};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use support::{
    detect_egress_iface, icmp_code, py_sock, run_cmd_in_cgroup, run_curl_in_cgroup,
    start_h2c_upstream, start_http1_upstream, start_https_upstream, tcp_code, udp_code,
    write_readable_pem, TestCgroup,
};

const ISOLATED_UID: u32 = 59944;
const PROBE_EXTERNAL_IP: &str = "198.51.100.44";

fn isolated_spec(policy: EgressPolicy) -> OperatorSpec {
    OperatorSpec {
        id: "op-sec-suite".into(),
        node_id: "node04".into(),
        name: "sec-suite".into(),
        role: OperatorRole::Isolated,
        linux_username: "op-sec-suite".into(),
        uid: Some(ISOLATED_UID),
        gid: Some(ISOLATED_UID),
        home_dir: "/home/op-sec-suite".into(),
        path_grants: vec![],
        egress_policy: policy,
        enabled: true,
        health_error: None,
        created_at: 1,
        updated_at: 1,
    }
}

fn out_str(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Self-re-exec child helper that opens ONE TCP/HTTP2 connection inside the cgroup as
/// `ISOLATED_UID` and fires `/api/slow` + `/admin` concurrently via `tokio::join!`.
#[tokio::test]
async fn h2_concurrent_child_helper() {
    let Ok(addr_s) = std::env::var("OPENCODER_H2_HELPER_ADDR") else {
        return;
    };
    let host = std::env::var("OPENCODER_H2_HELPER_HOST").unwrap();
    let ca_path = std::env::var("OPENCODER_H2_HELPER_CA").ok();
    let ca_pem = ca_path.map(|p| std::fs::read_to_string(p).unwrap());
    let addr: SocketAddr = addr_s.parse().unwrap();
    let (st1, body1, st2) =
        support::h2_probe::run_single_conn_concurrent_h2(addr, &host, ca_pem.as_deref()).await;
    println!("H2_CONCURRENT_RESULT={st1}|{body1}|{st2}");
}

fn run_h2_concurrent_probe(
    probe_exe: &Path,
    cgroup: &Path,
    uid: u32,
    addr: SocketAddr,
    host: &str,
    ca_path: Option<&Path>,
) -> String {
    let procs = cgroup.join("cgroup.procs");
    let mut cmd = Command::new(probe_exe);
    cmd.args(["--exact", "h2_concurrent_child_helper", "--nocapture"])
        .env("OPENCODER_H2_HELPER_ADDR", addr.to_string())
        .env("OPENCODER_H2_HELPER_HOST", host)
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("http_proxy")
        .env_remove("https_proxy");
    if let Some(ca) = ca_path {
        cmd.env("OPENCODER_H2_HELPER_CA", ca);
    } else {
        cmd.env_remove("OPENCODER_H2_HELPER_CA");
    }
    unsafe {
        cmd.pre_exec(move || {
            std::fs::write(&procs, format!("{}\n", libc::getpid()))?;
            if uid != 0 && (libc::setgid(uid) != 0 || libc::setuid(uid) != 0) {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = cmd.output().expect("spawn concurrent h2 child");
    assert!(
        out.status.success(),
        "h2 child failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("H2_CONCURRENT_RESULT="))
        .expect("missing H2_CONCURRENT_RESULT line")
        .to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn six_scenario_real_host_ebpf_l4_and_l7_security_suite() {
    let probe = probe_ebpf_environment(Path::new("/sys/fs/cgroup"));
    if !probe.is_ready() || !probe.bpffs_mounted {
        eprintln!("skipping 04-4 real host suite: {:?}", probe.error);
        return;
    }

    let (h1_port, h1_task) = start_http1_upstream().await;
    let (h2c_port, h2c_task) = start_h2c_upstream().await;
    let (tls_port, upstream_ca_pem, tls_task) =
        start_https_upstream(&["sni.example.com", "mitm.example.com", "evil.example.com"]).await;
    let l4_tcp_ok = TcpListener::bind("127.0.0.2:0").unwrap();
    let l4_tcp_ok_port = l4_tcp_ok.local_addr().unwrap().port();
    let l4_tcp_bad = TcpListener::bind("127.0.0.2:0").unwrap();
    let l4_tcp_bad_port = l4_tcp_bad.local_addr().unwrap().port();
    let l4_udp_ok = UdpSocket::bind("127.0.0.2:0").unwrap();
    let l4_udp_ok_port = l4_udp_ok.local_addr().unwrap().port();

    let cgroup = TestCgroup::create("opencoder-suite");
    let tag = ulid::Ulid::new().to_string().to_ascii_lowercase();
    let pin_dir = PathBuf::from(format!(
        "/sys/fs/bpf/opencoder-suite-{}",
        &tag[tag.len() - 8..]
    ));

    let test_ip = vec![IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2))];
    let dns_overrides: BTreeMap<String, Vec<IpAddr>> = [
        "api.example.com",
        "sni.example.com",
        "mitm.example.com",
        "evil.example.com",
    ]
    .into_iter()
    .map(|h| (h.to_owned(), test_ip.clone()))
    .collect();

    let runtime = EbpfRuntime::start(EbpfRuntimeConfig {
        cgroup_path: cgroup.path.clone(),
        pin_dir: Some(pin_dir.clone()),
        l7_config: L7ServerConfig {
            bind_v4: SocketAddr::from(([127, 0, 0, 1], 0)),
            bind_v6: None,
            verify_dns_binding: true,
            dns_overrides,
            upstream_extra_ca_pems: vec![upstream_ca_pem.clone()],
        },
        audit_capacity: 2048,
        ca_label: "node04-suite".into(),
        audit_allow: true,
    })
    .await
    .expect("start full EbpfRuntime with 10 hooks pinned on bpffs");
    runtime
        .set_l7_ports(&[h1_port, h2c_port, tls_port])
        .unwrap();

    let pem_dir = std::env::temp_dir().join(format!("opencoder-suite-ca-{}", ulid::Ulid::new()));
    let upstream_ca = write_readable_pem(&pem_dir, "upstream-ca.pem", &upstream_ca_pem);
    let operator_ca = write_readable_pem(&pem_dir, "operator-ca.pem", runtime.ca_cert_pem());
    let probe_exe = pem_dir.join("h2-probe-bin");
    std::fs::copy(std::env::current_exe().unwrap(), &probe_exe).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&probe_exe, std::fs::Permissions::from_mode(0o755)).unwrap();

    // === SCENARIO 1: L4 DenyAll (TCP + UDP + ICMP -> EPERM) + tcpdump zero outbound packets ===
    runtime
        .sync_operator(&isolated_spec(EgressPolicy::DenyAll))
        .unwrap();

    let iface = detect_egress_iface(PROBE_EXTERNAL_IP).expect("detect host egress NIC");
    let pcap = pem_dir.join("deny_all.pcap");
    let mut tcpdump = Command::new("tcpdump")
        .args([
            "-nn",
            "-U",
            "-i",
            &iface,
            "-w",
            pcap.to_str().unwrap(),
            "host",
            PROBE_EXTERNAL_IP,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start tcpdump on host NIC");
    tokio::time::sleep(Duration::from_millis(250)).await;

    assert_eq!(
        py_sock(
            &cgroup.path,
            ISOLATED_UID,
            &tcp_code(PROBE_EXTERNAL_IP, 443)
        ),
        format!("ERR:{}", libc::EPERM)
    );
    assert_eq!(
        py_sock(
            &cgroup.path,
            ISOLATED_UID,
            &udp_code(PROBE_EXTERNAL_IP, 5353)
        ),
        format!("ERR:{}", libc::EPERM)
    );
    assert_eq!(
        py_sock(&cgroup.path, ISOLATED_UID, &icmp_code(PROBE_EXTERNAL_IP)),
        format!("ERR:{}", libc::EPERM)
    );
    let ping_out = run_cmd_in_cgroup(
        &cgroup.path,
        ISOLATED_UID,
        "ping",
        &["-c", "1", "-W", "1", PROBE_EXTERNAL_IP],
    );
    assert!(
        !ping_out.status.success(),
        "ping must be blocked in DenyAll"
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    unsafe {
        libc::kill(tcpdump.id() as libc::pid_t, libc::SIGINT);
    }
    let _ = tcpdump.wait();
    let pcap_read = Command::new("tcpdump")
        .args(["-nn", "-r", pcap.to_str().unwrap()])
        .output()
        .unwrap();
    let leaked: Vec<&str> = std::str::from_utf8(&pcap_read.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(
        leaked.len(),
        0,
        "tcpdump saw leaked packets on {iface}: {leaked:?}"
    );
    println!("[SCENARIO 1 PASS] DenyAll TCP+UDP+ICMP=EPERM, tcpdump({iface}) packets=0");

    // === SCENARIO 2: L4 Allowlist + SSRF (169.254.169.254) + QUIC (UDP/443) block ===
    runtime
        .sync_operator(&isolated_spec(EgressPolicy::Enforced {
            l4: L4EgressRule {
                cidrs: vec!["0.0.0.0/0".into(), "127.0.0.2/32".into()],
                ports: vec![
                    PortRange::single(l4_tcp_ok_port),
                    PortRange::single(l4_udp_ok_port),
                ],
                proto: L4Proto::Both,
                allow_dns: true,
                block_private_ssrf: true,
                block_quic: true,
            },
            l7: vec![],
        }))
        .unwrap();
    assert_eq!(
        py_sock(
            &cgroup.path,
            ISOLATED_UID,
            &tcp_code("127.0.0.2", l4_tcp_ok_port)
        ),
        "OK"
    );
    assert_eq!(
        py_sock(
            &cgroup.path,
            ISOLATED_UID,
            &udp_code("127.0.0.2", l4_udp_ok_port)
        ),
        "OK"
    );
    assert_eq!(
        py_sock(
            &cgroup.path,
            ISOLATED_UID,
            &tcp_code("127.0.0.2", l4_tcp_bad_port)
        ),
        format!("ERR:{}", libc::EPERM)
    );
    assert_eq!(
        py_sock(
            &cgroup.path,
            ISOLATED_UID,
            &tcp_code("169.254.169.254", l4_tcp_ok_port)
        ),
        format!("ERR:{}", libc::EPERM)
    );
    assert_eq!(
        py_sock(
            &cgroup.path,
            ISOLATED_UID,
            &udp_code(PROBE_EXTERNAL_IP, 443)
        ),
        format!("ERR:{}", libc::EPERM)
    );
    println!("[SCENARIO 2 PASS] L4 Allowlist pass + disallowed port/169.254.169.254 SSRF/UDP-443 QUIC=EPERM");

    // === SCENARIOS 3, 4, 5: L7 HTTP/1.1 + concurrent HTTP/2 (h2 & h2c) + HTTPS SNI/MitmL7 ===
    let l7_rules = vec![
        L7HttpRule {
            hosts: vec!["api.example.com".into()],
            methods: vec!["GET".into()],
            path_prefixes: vec!["/api/allowed".into(), "/api/slow".into()],
            protocols: vec![L7Proto::Http1, L7Proto::Http2],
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
            path_prefixes: vec!["/api/allowed".into(), "/api/slow".into()],
            protocols: vec![L7Proto::Http1, L7Proto::Http2],
            tls_mode: TlsInspectMode::MitmL7,
        },
    ];
    runtime
        .sync_operator(&isolated_spec(EgressPolicy::Enforced {
            l4: L4EgressRule {
                cidrs: vec!["127.0.0.2/32".into()],
                ports: vec![],
                proto: L4Proto::Tcp,
                allow_dns: true,
                block_private_ssrf: true,
                block_quic: true,
            },
            l7: l7_rules,
        }))
        .unwrap();

    // Scenario 3: HTTP/1.1 without proxy env
    let res_h1 = format!("api.example.com:{h1_port}:127.0.0.2");
    assert_eq!(
        out_str(&run_curl_in_cgroup(
            &cgroup.path,
            ISOLATED_UID,
            &[
                "-sS",
                "--http1.1",
                "--resolve",
                &res_h1,
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("http://api.example.com:{h1_port}/api/allowed"),
            ]
        )),
        "200"
    );
    assert_eq!(
        out_str(&run_curl_in_cgroup(
            &cgroup.path,
            ISOLATED_UID,
            &[
                "-sS",
                "--http1.1",
                "-X",
                "POST",
                "--resolve",
                &res_h1,
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("http://api.example.com:{h1_port}/api/allowed"),
            ]
        )),
        "403"
    );
    assert_eq!(
        out_str(&run_curl_in_cgroup(
            &cgroup.path,
            ISOLATED_UID,
            &[
                "-sS",
                "--http1.1",
                "--resolve",
                &res_h1,
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("http://api.example.com:{h1_port}/admin"),
            ]
        )),
        "403"
    );
    println!("[SCENARIO 3 PASS] L7 HTTP/1.1 GET /api/allowed=200, POST=403, /admin=403 (zero HTTP_PROXY)");

    // Scenario 4: TRUE concurrent multiplexed HTTP/2 streams on ONE TCP connection (both h2c & h2!)
    let h2c_res = run_h2_concurrent_probe(
        &probe_exe,
        &cgroup.path,
        ISOLATED_UID,
        SocketAddr::from(([127, 0, 0, 2], h2c_port)),
        "api.example.com",
        None,
    );
    assert_eq!(h2c_res, "200|h2c:/api/slow|403");
    let h2_tls_res = run_h2_concurrent_probe(
        &probe_exe,
        &cgroup.path,
        ISOLATED_UID,
        SocketAddr::from(([127, 0, 0, 2], tls_port)),
        "mitm.example.com",
        Some(&operator_ca),
    );
    assert_eq!(h2_tls_res, "200|tls:/api/slow|403");
    println!("[SCENARIO 4 PASS] Single-conn concurrent multiplexed HTTP/2 h2c=({h2c_res}) h2-TLS=({h2_tls_res})");

    // Scenario 5: HTTPS SniOnly & MitmL7 negative checks (evil SNI, raw IP, domain fronting)
    let res_sni = format!("sni.example.com:{tls_port}:127.0.0.2");
    assert_eq!(
        out_str(&run_curl_in_cgroup(
            &cgroup.path,
            ISOLATED_UID,
            &[
                "-sS",
                "--http2",
                "--cacert",
                upstream_ca.to_str().unwrap(),
                "--resolve",
                &res_sni,
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("https://sni.example.com:{tls_port}/ok"),
            ]
        )),
        "200"
    );
    let res_evil = format!("evil.example.com:{tls_port}:127.0.0.2");
    assert!(!run_curl_in_cgroup(
        &cgroup.path,
        ISOLATED_UID,
        &[
            "-sS",
            "--cacert",
            upstream_ca.to_str().unwrap(),
            "--resolve",
            &res_evil,
            &format!("https://evil.example.com:{tls_port}/secret"),
        ]
    )
    .status
    .success());
    assert!(!run_curl_in_cgroup(
        &cgroup.path,
        ISOLATED_UID,
        &["-sS", "-k", &format!("https://127.0.0.2:{tls_port}/secret"),]
    )
    .status
    .success());
    let res_mitm = format!("mitm.example.com:{tls_port}:127.0.0.2");
    assert_eq!(
        out_str(&run_curl_in_cgroup(
            &cgroup.path,
            ISOLATED_UID,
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
                &format!("https://mitm.example.com:{tls_port}/api/allowed"),
            ]
        )),
        "403"
    );
    println!("[SCENARIO 5 PASS] HTTPS SniOnly=200, evil SNI & raw IP blocked, MitmL7 fronting=403");

    // === SCENARIO 6: Root exemption + live hot-update + RingBuf audit + bpftool verification ===
    assert_eq!(
        py_sock(&cgroup.path, 0, &tcp_code("127.0.0.2", l4_tcp_bad_port)),
        "OK"
    );
    assert_eq!(
        out_str(&run_curl_in_cgroup(
            &cgroup.path,
            0,
            &[
                "-sS",
                "--http1.1",
                "--resolve",
                &res_h1,
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("http://api.example.com:{h1_port}/admin"),
            ]
        )),
        "200"
    );
    runtime
        .sync_operator(&isolated_spec(EgressPolicy::Full))
        .unwrap();
    assert_eq!(
        py_sock(
            &cgroup.path,
            ISOLATED_UID,
            &tcp_code("127.0.0.2", l4_tcp_bad_port)
        ),
        "OK"
    );

    tokio::time::sleep(Duration::from_millis(100)).await;
    let events = runtime.audit_events(Some("op-sec-suite"), 500);
    assert!(events
        .iter()
        .any(|e| e.layer == "l4" && e.proto == "icmp" && e.decision == "deny"));
    assert!(events
        .iter()
        .any(|e| e.layer == "l4" && e.reason.as_deref() == Some("block_quic")));
    assert!(events
        .iter()
        .any(|e| e.layer == "l4" && e.reason.as_deref() == Some("block_private_ssrf")));
    assert!(events
        .iter()
        .any(|e| e.layer == "l7" && e.proto == "http2" && e.decision == "deny"));

    let bp_prog = String::from_utf8_lossy(
        &Command::new("bpftool")
            .args(["prog", "list"])
            .output()
            .unwrap()
            .stdout,
    )
    .into_owned();
    let bp_map = String::from_utf8_lossy(
        &Command::new("bpftool")
            .args(["map", "list"])
            .output()
            .unwrap()
            .stdout,
    )
    .into_owned();
    let bp_link = String::from_utf8_lossy(
        &Command::new("bpftool")
            .args(["link", "list"])
            .output()
            .unwrap()
            .stdout,
    )
    .into_owned();
    for map_name in [
        "OP_POLICY_MAP",
        "OP_L4_ALLOW_V4",
        "OP_L4_ALLOW_V6",
        "OP_AUDIT_RINGB",
        "OP_PEER_ORIG_D",
    ] {
        assert!(
            bp_map.contains(map_name),
            "bpftool map list missing {map_name}:\n{bp_map}"
        );
    }
    assert!(
        bp_prog.contains("op_connect4")
            && bp_prog.contains("op_sock_ops")
            && bp_prog.contains("op_cgroup_egres")
    );
    assert!(bp_link.contains("cgroup") && bp_link.contains("sock_ops"));
    println!("[SCENARIO 6 PASS] root exempt, hot-update instant, audit_events={}, bpftool prog/map/link verified!", events.len());
    println!("--- BPFTOOL MAP SUMMARY ---");
    for line in bp_map.lines().filter(|l| l.contains("OP_")) {
        println!("  {line}");
    }
    println!("--- BPFTOOL PROG SUMMARY ---");
    for line in bp_prog.lines().filter(|l| l.contains("op_")) {
        println!("  {line}");
    }
    println!(
        "--- BPFTOOL LINK SUMMARY (pinned under {}) ---",
        pin_dir.display()
    );
    for line in bp_link
        .lines()
        .filter(|l| l.contains("cgroup") || l.contains("sock_ops") || l.contains("opencoder-suite"))
    {
        println!("  {line}");
    }

    let _ = std::fs::remove_dir_all(&pem_dir);
    runtime.shutdown();
    drop(runtime);
    let _ = std::fs::remove_dir(&pin_dir);
    h1_task.abort();
    h2c_task.abort();
    tls_task.abort();
}

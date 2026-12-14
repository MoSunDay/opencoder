//! Real Linux kernel BPF verifier, cgroup v2 hook attachment, L4 enforcement,
//! SSRF/QUIC blocking, root/unmanaged UID fast-path exemption, and RingBuf
//! audit verification suite for `opencoder-ebpf-net` (04-1).
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{EgressPolicy, L4EgressRule, L4Proto, PortRange};
use opencoder_ebpf_net::abi::{
    AUDIT_ACTION_DENY, AUDIT_REASON_BLOCK_QUIC, AUDIT_REASON_BLOCK_SSRF, AUDIT_REASON_DENY_ALL,
    AUDIT_REASON_PORT_NOT_ALLOWED, IPPROTO_TCP, IPPROTO_UDP,
};
use opencoder_ebpf_net::{probe_ebpf_environment, CompileOptions, EbpfNetEngine};
use std::net::{TcpListener, UdpSocket};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const TEST_ISOLATED_UID: u32 = 59901;
const TEST_UNMANAGED_UID: u32 = 59902;

struct TestCgroup {
    path: PathBuf,
}

impl TestCgroup {
    fn create() -> Self {
        let id = ulid::Ulid::new().to_string().to_ascii_lowercase();
        let path = PathBuf::from(format!(
            "/sys/fs/cgroup/opencoder-ebpf-test-{}",
            &id[id.len() - 10..]
        ));
        std::fs::create_dir(&path).expect("create isolated test cgroup v2");
        Self { path }
    }
}

impl Drop for TestCgroup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.path);
    }
}

/// Spawn a tiny Python socket probe inside `cgroup` running as `uid`.
/// Returns stdout trimmed: `"OK"` or `"ERR:<errno>"`.
fn run_socket_probe(cgroup: &Path, uid: u32, py_code: &str) -> String {
    let procs_path = cgroup.join("cgroup.procs");
    let mut cmd = Command::new("python3");
    cmd.args(["-c", py_code]);
    unsafe {
        cmd.pre_exec(move || {
            let pid_bytes = format!("{}\n", libc::getpid());
            std::fs::write(&procs_path, pid_bytes)?;
            if uid != 0 {
                if libc::setgid(uid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::setuid(uid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let out = cmd.output().expect("spawn python3 probe");
    assert!(
        out.status.success(),
        "probe exited {:?}, stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn tcp_connect_probe_script(host: &str, port: u16, ipv6: bool) -> String {
    let family = if ipv6 {
        "socket.AF_INET6"
    } else {
        "socket.AF_INET"
    };
    format!(
        concat!(
            "import socket\n",
            "s = socket.socket({family}, socket.SOCK_STREAM)\n",
            "s.settimeout(1.0)\n",
            "try:\n",
            "    s.connect(('{host}', {port}))\n",
            "    print('OK')\n",
            "except OSError as e:\n",
            "    print(f'ERR:{{e.errno}}')\n",
            "finally:\n",
            "    s.close()\n",
        ),
        family = family,
        host = host,
        port = port,
    )
}

fn udp_send_probe_script(host: &str, port: u16, ipv6: bool) -> String {
    let family = if ipv6 {
        "socket.AF_INET6"
    } else {
        "socket.AF_INET"
    };
    format!(
        concat!(
            "import socket\n",
            "s = socket.socket({family}, socket.SOCK_DGRAM)\n",
            "s.settimeout(1.0)\n",
            "try:\n",
            "    s.sendto(b'ping', ('{host}', {port}))\n",
            "    print('OK')\n",
            "except OSError as e:\n",
            "    print(f'ERR:{{e.errno}}')\n",
            "finally:\n",
            "    s.close()\n",
        ),
        family = family,
        host = host,
        port = port,
    )
}

#[test]
fn real_kernel_verifier_attach_l4_enforcement_and_ringbuf_audit() {
    let report = probe_ebpf_environment(Path::new("/sys/fs/cgroup"));
    if !report.is_ready() {
        eprintln!("skipping real eBPF test: {:?}", report.error);
        return;
    }

    let cgroup = TestCgroup::create();
    let mut engine = EbpfNetEngine::attach(
        &cgroup.path,
        CompileOptions {
            allow_loopback_in_deny_all: true,
            l7_redirect_port: 0,
            l7_redirect_port6: 0,
            audit_allow: true,
        },
    )
    .expect("load CO-RE eBPF ELF and attach all 6 cgroup v2 hooks");

    let health = engine.health();
    assert!(health.btf_available);
    assert!(health.cgroup_v2);
    assert_eq!(health.attached_hooks.len(), 10);
    assert!(health.last_error.is_none());

    // Local TCP/UDP fixtures on 127.0.0.2 & 127.0.0.1 for zero-internet deterministic tests.
    let tcp_allowed = TcpListener::bind("127.0.0.2:0").unwrap();
    let allowed_port = tcp_allowed.local_addr().unwrap().port();
    let tcp_denied_port = TcpListener::bind("127.0.0.2:0").unwrap();
    let denied_port = tcp_denied_port.local_addr().unwrap().port();
    let tcp_control = TcpListener::bind("127.0.0.1:0").unwrap();
    let control_port = tcp_control.local_addr().unwrap().port();
    let udp_allowed = UdpSocket::bind("127.0.0.2:0").unwrap();
    let udp_port = udp_allowed.local_addr().unwrap().port();

    // 1. DenyAll mode: non-loopback TCP & UDP immediately return EPERM (errno 1) + RingBuf event.
    engine
        .apply_policy(TEST_ISOLATED_UID, &EgressPolicy::DenyAll)
        .expect("apply DenyAll");
    assert_eq!(engine.health().active_policy_entries, 1);

    // Non-loopback TCP connect blocked at kernel connect4 before SYN leaves!
    let res = run_socket_probe(
        &cgroup.path,
        TEST_ISOLATED_UID,
        &tcp_connect_probe_script("198.51.100.1", 443, false),
    );
    assert_eq!(res, format!("ERR:{}", libc::EPERM));

    // Non-loopback UDP sendmsg blocked at kernel sendmsg4!
    let res = run_socket_probe(
        &cgroup.path,
        TEST_ISOLATED_UID,
        &udp_send_probe_script("198.51.100.1", 5353, false),
    );
    assert_eq!(res, format!("ERR:{}", libc::EPERM));

    // Non-loopback IPv6 TCP blocked at connect6!
    let res = run_socket_probe(
        &cgroup.path,
        TEST_ISOLATED_UID,
        &tcp_connect_probe_script("2001:db8::1", 443, true),
    );
    assert_eq!(res, format!("ERR:{}", libc::EPERM));

    let events = engine.drain_audit_events().unwrap();
    assert!(
        events.iter().any(|e| {
            e.uid == TEST_ISOLATED_UID
                && e.proto == IPPROTO_TCP
                && e.action == AUDIT_ACTION_DENY
                && e.reason == AUDIT_REASON_DENY_ALL
                && e.dst_port == 443
        }),
        "expected TCP DenyAll RingBuf event, got: {events:?}"
    );
    assert!(
        events.iter().any(|e| {
            e.uid == TEST_ISOLATED_UID
                && e.proto == IPPROTO_UDP
                && e.action == AUDIT_ACTION_DENY
                && e.reason == AUDIT_REASON_DENY_ALL
                && e.dst_port == 5353
        }),
        "expected UDP DenyAll RingBuf event, got: {events:?}"
    );

    // 2. Root (uid == 0) & unmanaged UID fast-path exemption inside the same cgroup!
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            0,
            &tcp_connect_probe_script("127.0.0.1", control_port, false),
        ),
        "OK"
    );
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_UNMANAGED_UID,
            &tcp_connect_probe_script("127.0.0.1", control_port, false),
        ),
        "OK"
    );

    // 3. Enforced L4 mode: broad 0.0.0.0/0 + explicit 127.0.0.2/32 override + SSRF & QUIC block!
    let enforced = EgressPolicy::Enforced {
        l4: L4EgressRule {
            cidrs: vec!["0.0.0.0/0".into(), "127.0.0.2/32".into()],
            ports: vec![PortRange::single(allowed_port), PortRange::single(udp_port)],
            proto: L4Proto::Both,
            allow_dns: true,
            block_private_ssrf: true,
            block_quic: true,
        },
        l7: vec![],
    };
    engine
        .apply_policy(TEST_ISOLATED_UID, &enforced)
        .expect("hot-update to Enforced");
    let _ = engine.drain_audit_events().unwrap();

    // Allowed explicit CIDR + allowed TCP/UDP ports pass!
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_ISOLATED_UID,
            &tcp_connect_probe_script("127.0.0.2", allowed_port, false),
        ),
        "OK"
    );
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_ISOLATED_UID,
            &udp_send_probe_script("127.0.0.2", udp_port, false),
        ),
        "OK"
    );

    // Allowed CIDR + disallowed port fails with EPERM!
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_ISOLATED_UID,
            &tcp_connect_probe_script("127.0.0.2", denied_port, false),
        ),
        format!("ERR:{}", libc::EPERM)
    );

    // Private loopback 127.0.0.1 (control plane) blocked by SSRF even with 0.0.0.0/0!
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_ISOLATED_UID,
            &tcp_connect_probe_script("127.0.0.1", control_port, false),
        ),
        format!("ERR:{}", libc::EPERM)
    );

    // Cloud metadata 169.254.169.254 blocked by SSRF (both IPv4 & IPv4-mapped IPv6)!
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_ISOLATED_UID,
            &tcp_connect_probe_script("169.254.169.254", allowed_port, false),
        ),
        format!("ERR:{}", libc::EPERM)
    );
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_ISOLATED_UID,
            &tcp_connect_probe_script("::ffff:169.254.169.254", allowed_port, true),
        ),
        format!("ERR:{}", libc::EPERM)
    );

    // QUIC UDP/443 blocked even with 0.0.0.0/0!
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_ISOLATED_UID,
            &udp_send_probe_script("198.51.100.1", 443, false),
        ),
        format!("ERR:{}", libc::EPERM)
    );

    let events = engine.drain_audit_events().unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.reason == AUDIT_REASON_PORT_NOT_ALLOWED && e.dst_port == denied_port),
        "expected PORT_NOT_ALLOWED audit event: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.reason == AUDIT_REASON_BLOCK_SSRF && e.family == 4),
        "expected IPv4 BLOCK_SSRF audit event: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.reason == AUDIT_REASON_BLOCK_SSRF && e.family == 6),
        "expected IPv4-mapped IPv6 BLOCK_SSRF audit event: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.reason == AUDIT_REASON_BLOCK_QUIC && e.dst_port == 443),
        "expected BLOCK_QUIC audit event: {events:?}"
    );

    // 4. Removing policy restores unrestricted access for that UID cleanly.
    engine.remove_policy(TEST_ISOLATED_UID).unwrap();
    assert_eq!(engine.health().active_policy_entries, 0);
    assert_eq!(
        run_socket_probe(
            &cgroup.path,
            TEST_ISOLATED_UID,
            &tcp_connect_probe_script("127.0.0.1", control_port, false),
        ),
        "OK"
    );
}

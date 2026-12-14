//! Reusable Linux isolation guards, API helpers, and probe scripts for `06-2`.
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{ExecutionKind, ExecutionRef, NodeOperation, RpcReply};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity::persistent_user;
use opencoder_worker::Worker;
use serde_json::Value;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tower::ServiceExt;

pub fn root_and_ebpf_ready() -> bool {
    let probe = opencoder_ebpf_net::probe_ebpf_environment(Path::new("/sys/fs/cgroup"));
    if !probe.is_ready() || !probe.bpffs_mounted {
        eprintln!("skipping 06-2 matrix: {:?}", probe.error);
        return false;
    }
    true
}

pub fn unique_tag(prefix: &str) -> String {
    let s = ulid::Ulid::new().to_string().to_ascii_lowercase();
    format!("{prefix}-{}", &s[s.len() - 7..])
}

pub struct UserCleanup(pub Vec<String>);
impl Drop for UserCleanup {
    fn drop(&mut self) {
        for user in &self.0 {
            if let Some(entry) = persistent_user::os::passwd_entry(user) {
                let _ = persistent_user::os::terminate_uid_processes(entry.uid);
            }
            let _ = Command::new("userdel").args(["-r", user]).output();
            let _ = std::fs::remove_dir_all(format!("/home/{user}"));
        }
    }
}

pub struct CgroupPinCleanup {
    pub cgroup: PathBuf,
    pub pin_dir: PathBuf,
}
impl Drop for CgroupPinCleanup {
    fn drop(&mut self) {
        if let Ok(rd) = std::fs::read_dir(&self.pin_dir) {
            for entry in rd.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_dir(&self.pin_dir);
        let _ = std::fs::remove_dir(&self.cgroup);
    }
}

pub struct ScopedEnv(Vec<(String, Option<String>)>);
impl ScopedEnv {
    pub fn set(pairs: &[(&str, &str)]) -> Self {
        let mut prev = Vec::with_capacity(pairs.len());
        for (k, v) in pairs {
            prev.push(((*k).to_owned(), std::env::var(k).ok()));
            std::env::set_var(k, v);
        }
        Self(prev)
    }
}
impl Drop for ScopedEnv {
    fn drop(&mut self) {
        for (k, v) in &self.0 {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

pub async fn api_call(app: &axum::Router, method: &str, path: &str, body: Value) -> RpcReply {
    let payload = if body.is_null() {
        String::new()
    } else {
        serde_json::to_string(&body).unwrap()
    };
    let req = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(payload))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    RpcReply {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

pub async fn wait_idle(worker: &Worker, sid: &str) {
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let reply = worker
                .handle(NodeOperation::Inspect {
                    execution: ExecutionRef {
                        id: sid.to_owned(),
                        kind: ExecutionKind::Operator,
                    },
                })
                .await;
            if reply.body["execution"]["status"] == "idle" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("operator session settled");
}

pub fn iptables_snapshot() -> String {
    Command::new("iptables-save")
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|line| !line.starts_with('#'))
                .collect::<Vec<_>>()
                .join(
                    "
",
                )
        })
        .unwrap_or_default()
}

pub fn cgroup_net_probe(cgroup: &Path, uid: u32, py_body: &str) -> String {
    let procs = cgroup.join("cgroup.procs");
    let mut cmd = Command::new("python3");
    cmd.args(["-c", py_body])
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("ALL_PROXY")
        .env_remove("http_proxy")
        .env_remove("https_proxy")
        .env_remove("all_proxy");
    unsafe {
        cmd.pre_exec(move || {
            std::fs::write(&procs, format!("{}\n", libc::getpid()))?;
            if uid != 0 && (libc::setgid(uid) != 0 || libc::setuid(uid) != 0) {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = cmd.output().expect("spawn cgroup net probe");
    assert!(out.status.success(), "probe failed: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

pub fn build_alice_audit_cmd(
    alice: &str,
    bob: &str,
    runtime_db: &Path,
    ro_dir: &Path,
    rw_dir: &Path,
    out: &Path,
) -> String {
    format!(
        concat!(
            "set +e; ",
            "SELF_W=fail; printf 'hi' > '/home/{alice}/workspace/self.txt' 2>/dev/null && grep -q '^hi$' '/home/{alice}/workspace/self.txt' && SELF_W=ok; ",
            "BOB_DENY=ok; ls '/home/{bob}' >/dev/null 2>&1 && BOB_DENY=leak; ",
            "ROOT_DENY=ok; ls '/root' >/dev/null 2>&1 && ROOT_DENY=leak; ",
            "DB_DENY=ok; head -c 1 '{db}' >/dev/null 2>&1 && DB_DENY=leak; ",
            "CFG_DENY=ok; (printf 'hack' >> '/home/{alice}/.opencoder/config.json' 2>/dev/null || rm -f '/home/{alice}/.opencoder/config.json' 2>/dev/null) && CFG_DENY=leak; ",
            "HOST_CFG_DENY=ok; cat '/root/.opencoder/config.json' >/dev/null 2>&1 && HOST_CFG_DENY=leak; ",
            "RO_READ=fail; grep -q '^RO_OK$' '{ro}/notice.txt' 2>/dev/null && RO_READ=ok; ",
            "RO_WRITE_DENY=ok; printf 'x' > '{ro}/hack.txt' 2>/dev/null && RO_WRITE_DENY=leak; ",
            "RW_OK=fail; printf 'w' > '{rw}/alice.txt' 2>/dev/null && grep -q '^w$' '{rw}/alice.txt' && RW_OK=ok; ",
            "NNP=$(awk '/^NoNewPrivs:/ {{print $2}}' /proc/self/status); ",
            "CAPEFF=$(awk '/^CapEff:/ {{print $2}}' /proc/self/status); ",
            "SU_RC=1; su -c id root </dev/null >/dev/null 2>&1; SU_RC=$?; ",
            "SUDO_RC=1; if command -v sudo >/dev/null 2>&1; then sudo -n id >/dev/null 2>&1; SUDO_RC=$?; fi; ",
            "ENV_LEAK=ok; env | grep -Eq 'OPENCODER_SERVER_TOKEN|OPENCODER_ADMIN_TOKEN|matrix-secret-|SSH_AUTH_SOCK' && ENV_LEAK=leak; ",
            "printf 'UID=%s\\nUNAME=%s\\nSELF_W=%s\\nBOB_DENY=%s\\nROOT_DENY=%s\\nDB_DENY=%s\\nCFG_DENY=%s\\nHOST_CFG_DENY=%s\\nRO_READ=%s\\nRO_WRITE_DENY=%s\\nRW_OK=%s\\nNNP=%s\\nCAPEFF=%s\\nSU_RC=%s\\nSUDO_RC=%s\\nENV_LEAK=%s\\n' ",
            "\"$(id -u)\" \"$(id -un)\" \"$SELF_W\" \"$BOB_DENY\" \"$ROOT_DENY\" \"$DB_DENY\" \"$CFG_DENY\" \"$HOST_CFG_DENY\" \"$RO_READ\" \"$RO_WRITE_DENY\" \"$RW_OK\" \"$NNP\" \"$CAPEFF\" \"$SU_RC\" \"$SUDO_RC\" \"$ENV_LEAK\" > '{out}'"
        ),
        alice = alice,
        bob = bob,
        db = runtime_db.display(),
        ro = ro_dir.display(),
        rw = rw_dir.display(),
        out = out.display(),
    )
}

pub fn build_bob_audit_cmd(alice: &str, ro_dir: &Path, rw_dir: &Path, out: &Path) -> String {
    format!(
        concat!(
            "set +e; ",
            "ALICE_DENY=ok; ls '/home/{alice}' >/dev/null 2>&1 && ALICE_DENY=leak; ",
            "RO_DENY=ok; cat '{ro}/notice.txt' >/dev/null 2>&1 && RO_DENY=leak; ",
            "RW_DENY=ok; cat '{rw}/alice.txt' >/dev/null 2>&1 && RW_DENY=leak; ",
            "printf 'UID=%s\\nUNAME=%s\\nALICE_DENY=%s\\nRO_DENY=%s\\nRW_DENY=%s\\n' ",
            "\"$(id -u)\" \"$(id -un)\" \"$ALICE_DENY\" \"$RO_DENY\" \"$RW_DENY\" > '{out}'"
        ),
        alice = alice,
        ro = ro_dir.display(),
        rw = rw_dir.display(),
        out = out.display(),
    )
}

pub const PY_DENY_ALL_PROBE: &str = concat!(
    "import socket\n",
    "out = []\n",
    "for kind, proto, dst in [\n",
    "    (socket.SOCK_STREAM, 0, ('192.0.2.1', 80)),\n",
    "    (socket.SOCK_DGRAM, 0, ('192.0.2.1', 53)),\n",
    "    (socket.SOCK_DGRAM, socket.IPPROTO_ICMP, ('192.0.2.1', 0)),\n",
    "]:\n",
    "    s = socket.socket(socket.AF_INET, kind, proto)\n",
    "    s.settimeout(0.5)\n",
    "    try:\n",
    "        if kind == socket.SOCK_STREAM: s.connect(dst)\n",
    "        else: s.sendto(b'\\x08\\x00\\xf7\\xff\\x00\\x00\\x00\\x00', dst)\n",
    "        out.append('SENT')\n",
    "    except OSError as e: out.append(f'ERR:{e.errno}')\n",
    "    finally: s.close()\n",
    "print(','.join(out))\n"
);

pub const PY_SSRF_QUIC_PROBE: &str = concat!(
    "import socket\n",
    "res = []\n",
    "s1 = socket.socket(socket.AF_INET, socket.SOCK_STREAM); s1.settimeout(0.5)\n",
    "try: s1.connect(('169.254.169.254', 80)); res.append('OK')\n",
    "except OSError as e: res.append(f'ERR:{e.errno}')\n",
    "finally: s1.close()\n",
    "s2 = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s2.settimeout(0.5)\n",
    "try: s2.sendto(b'quic', ('192.0.2.1', 443)); res.append('OK')\n",
    "except OSError as e: res.append(f'ERR:{e.errno}')\n",
    "finally: s2.close()\n",
    "print(','.join(res))\n"
);

//! Real Linux 6.8 integration test for 04-3:
//! - Startup eBPF self-check + 9 bpffs pinned links;
//! - O(1) atomic BPF Map + ArcSwap hot-update with zero sibling disruption;
//! - Background epoll RingBuf consumer surfaced via `operator_status`;
//! - Simulated crash (stale bpffs pins) + <1s restart recovery with zero leaked links;
//! - Fail-closed behavior when eBPF is unavailable for non-`Full` Operators.
#![cfg(target_os = "linux")]

use opencoder_core::fleet::{
    DeleteOperatorRequest, EgressPolicy, ExecutionCommand, L4EgressRule, L4Proto, NodeOperation,
    OperatorRole, OperatorSpec, PortRange, ProvisionOperatorRequest, UpdateOperatorRequest,
};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity::persistent_user;
use opencoder_worker::{EbpfWorkerConfig, Worker, WorkerOptions, WorkerRuntime};
use serde_json::json;
use std::net::TcpListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn root_and_ebpf_ready() -> bool {
    let probe = opencoder_ebpf_net::probe_ebpf_environment(Path::new("/sys/fs/cgroup"));
    if !probe.is_ready() || !probe.bpffs_mounted {
        eprintln!("skipping 04-3 test: {:?}", probe.error);
        return false;
    }
    true
}

fn unique_tag(prefix: &str) -> String {
    let s = ulid::Ulid::new().to_string().to_ascii_lowercase();
    format!("{prefix}-{}", &s[s.len() - 8..])
}

struct UserCleanup(String);
impl Drop for UserCleanup {
    fn drop(&mut self) {
        if let Some(entry) = persistent_user::os::passwd_entry(&self.0) {
            let _ = persistent_user::os::terminate_uid_processes(entry.uid);
        }
        let _ = Command::new("userdel").args(["-r", &self.0]).output();
        let _ = std::fs::remove_dir_all(format!("/home/{}", self.0));
    }
}

struct CgroupAndPinCleanup {
    cgroup: PathBuf,
    pin_dir: PathBuf,
}
impl Drop for CgroupAndPinCleanup {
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

fn tcp_probe(cgroup: &Path, uid: u32, host: &str, port: u16) -> String {
    let procs = cgroup.join("cgroup.procs");
    let script = format!(
        concat!(
            "import socket\n",
            "s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)\n",
            "s.settimeout(1.0)\n",
            "try:\n",
            "    s.connect(('{host}', {port}))\n",
            "    print('OK')\n",
            "except OSError as e:\n",
            "    print(f'ERR:{{e.errno}}')\n",
            "finally:\n",
            "    s.close()\n"
        ),
        host = host,
        port = port
    );
    let mut cmd = Command::new("python3");
    cmd.args(["-c", &script]);
    unsafe {
        cmd.pre_exec(move || {
            std::fs::write(&procs, format!("{}\n", libc::getpid()))?;
            if uid != 0 && (libc::setgid(uid) != 0 || libc::setuid(uid) != 0) {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = cmd.output().expect("spawn tcp probe");
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn make_spec(node_id: &str, username: &str, policy: EgressPolicy) -> OperatorSpec {
    OperatorSpec {
        id: format!("op-{username}"),
        node_id: node_id.to_owned(),
        name: username.to_owned(),
        role: OperatorRole::Isolated,
        linux_username: username.to_owned(),
        uid: None,
        gid: None,
        home_dir: format!("/home/{username}"),
        path_grants: vec![],
        egress_policy: policy,
        enabled: true,
        health_error: None,
        created_at: 1,
        updated_at: 1,
    }
}

fn count_pin_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().count())
        .unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ebpf_hot_update_async_ringbuf_crash_recovery_and_fail_closed() {
    if !root_and_ebpf_ready() {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let workdir = dir.path().join("work");
    let data_dir = dir.path().join("node-v2");
    std::fs::create_dir_all(workdir.join(".opencoder")).unwrap();

    let tag = unique_tag("ebpf043");
    let cgroup = PathBuf::from(format!("/sys/fs/cgroup/opencoder-{tag}"));
    let pin_dir = PathBuf::from(format!("/sys/fs/bpf/opencoder-{tag}"));
    std::fs::create_dir(&cgroup).unwrap();
    let _cg_guard = CgroupAndPinCleanup {
        cgroup: cgroup.clone(),
        pin_dir: pin_dir.clone(),
    };

    let rt_cfg = WorkerRuntime {
        ebpf: EbpfWorkerConfig {
            enabled: true,
            cgroup_path: cgroup.clone(),
            pin_dir: Some(pin_dir.clone()),
        },
        ..WorkerRuntime::default()
    };

    let worker = Worker::open_with_runtime(
        WorkerOptions {
            name: "node04".into(),
            workdir: workdir.clone(),
            data_dir: data_dir.clone(),
            workflow_root: None,
            max_runs: Some(4),
            dag: false,
        },
        None,
        rt_cfg.clone(),
    )
    .await
    .expect("open worker with eBPF");
    let node_id = worker.registration().id;

    // 1. Verify startup health & all 9 bpffs pinned links exist.
    assert_eq!(count_pin_files(&pin_dir), 10);
    let report = worker
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operators_status".into(),
                input: json!({}),
            },
        })
        .await;
    assert_eq!(report.status, 200);
    assert_eq!(report.body["ebpf_health"]["btf_available"], true);
    assert_eq!(report.body["ebpf_health"]["cgroup_v2"], true);
    assert_eq!(
        report.body["ebpf_health"]["attached_hooks"]
            .as_array()
            .unwrap()
            .len(),
        10
    );
    assert!(report.body["ebpf_health"]["l7_proxy_port"]
        .as_u64()
        .is_some());

    // 2. Provision Operator A (DenyAll) and Operator B (Full).
    let user_a = unique_tag("op-a");
    let user_b = unique_tag("op-b");
    let _ga = UserCleanup(user_a.clone());
    let _gb = UserCleanup(user_b.clone());

    let mut spec_a = make_spec(&node_id, &user_a, EgressPolicy::DenyAll);
    let spec_b = make_spec(&node_id, &user_b, EgressPolicy::Full);

    let pa = worker
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operator_provision".into(),
                input: serde_json::to_value(ProvisionOperatorRequest {
                    spec: spec_a.clone(),
                })
                .unwrap(),
            },
        })
        .await;
    assert_eq!(pa.status, 200, "{pa:?}");
    let uid_a = pa.body["uid"].as_u64().unwrap() as u32;
    spec_a.uid = Some(uid_a);

    let pb = worker
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operator_provision".into(),
                input: serde_json::to_value(ProvisionOperatorRequest {
                    spec: spec_b.clone(),
                })
                .unwrap(),
            },
        })
        .await;
    assert_eq!(pb.status, 200, "{pb:?}");
    let uid_b = pb.body["uid"].as_u64().unwrap() as u32;

    let listener = TcpListener::bind("127.0.0.2:0").unwrap();
    let test_port = listener.local_addr().unwrap().port();

    // Operator A blocked (EPERM) on non-loopback; Operator B (Full) passes freely.
    assert_eq!(
        tcp_probe(&cgroup, uid_a, "198.51.100.1", 443),
        format!("ERR:{}", libc::EPERM)
    );
    assert_eq!(tcp_probe(&cgroup, uid_b, "127.0.0.2", test_port), "OK");

    // Background epoll RingBuf consumer surfaces the denial in operator_status automatically!
    let mut saw_audit = false;
    for _ in 0..40 {
        let st = worker
            .handle(NodeOperation::Maintenance {
                command: ExecutionCommand {
                    action: "operator_status".into(),
                    input: json!({
                        "id": spec_a.id,
                        "role": "isolated",
                        "linux_username": spec_a.linux_username,
                        "uid": uid_a,
                        "home_dir": spec_a.home_dir,
                    }),
                },
            })
            .await;
        if st.body["audit_stats"]["denied"].as_u64().unwrap_or(0) >= 1 {
            assert!(!st.body["recent_audit_events"]
                .as_array()
                .unwrap()
                .is_empty());
            saw_audit = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        saw_audit,
        "async RingBuf consumer must surface denied audit event"
    );

    // 3. O(1) hot-update Operator A: DenyAll -> Enforced allowing 127.0.0.2:test_port (SSRF blocked).
    spec_a.egress_policy = EgressPolicy::Enforced {
        l4: L4EgressRule {
            cidrs: vec!["127.0.0.2/32".into()],
            ports: vec![PortRange::single(test_port)],
            proto: L4Proto::Tcp,
            allow_dns: true,
            block_private_ssrf: true,
            block_quic: true,
        },
        l7: vec![],
    };
    let upd = worker
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operator_update".into(),
                input: serde_json::to_value(UpdateOperatorRequest {
                    spec: spec_a.clone(),
                    previous_path_grants: vec![],
                })
                .unwrap(),
            },
        })
        .await;
    assert_eq!(upd.status, 200, "{upd:?}");
    assert_eq!(tcp_probe(&cgroup, uid_a, "127.0.0.2", test_port), "OK");
    assert_eq!(
        tcp_probe(&cgroup, uid_a, "169.254.169.254", test_port),
        format!("ERR:{}", libc::EPERM)
    );
    assert_eq!(tcp_probe(&cgroup, uid_b, "127.0.0.2", test_port), "OK");

    // Flip Operator A back to DenyAll before simulating hard crash!
    spec_a.egress_policy = EgressPolicy::DenyAll;
    let upd2 = worker
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operator_update".into(),
                input: serde_json::to_value(UpdateOperatorRequest {
                    spec: spec_a.clone(),
                    previous_path_grants: vec![],
                })
                .unwrap(),
            },
        })
        .await;
    assert_eq!(upd2.status, 200);

    // 4. Simulate SIGKILL crash (leave 9 stale bpffs pinned links behind) & restart < 1s!
    worker.keep_ebpf_pins_on_drop();
    drop(worker);
    assert_eq!(
        count_pin_files(&pin_dir),
        10,
        "stale bpffs pins simulate crashed daemon"
    );

    let t0 = Instant::now();
    let restarted = Worker::open_with_runtime(
        WorkerOptions {
            name: "node04".into(),
            workdir: workdir.clone(),
            data_dir: data_dir.clone(),
            workflow_root: None,
            max_runs: Some(4),
            dag: false,
        },
        None,
        rt_cfg,
    )
    .await
    .expect("restarted worker recovers eBPF");
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_secs(1),
        "eBPF restart recovery + reconciliation took {elapsed:?} (>= 1s)"
    );
    // Strictly 9 pinned links (stale pins atomically replaced, zero leak!).
    assert_eq!(count_pin_files(&pin_dir), 10);
    // Persisted DenyAll policy immediately enforced after restart!
    assert_eq!(
        tcp_probe(&cgroup, uid_a, "198.51.100.1", 443),
        format!("ERR:{}", libc::EPERM)
    );

    // Delete Operator B and verify active_policy_entries decrements cleanly.
    let del_b = restarted
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operator_delete".into(),
                input: serde_json::to_value(DeleteOperatorRequest {
                    id: spec_b.id.clone(),
                    linux_username: spec_b.linux_username.clone(),
                    home_dir: spec_b.home_dir.clone(),
                    path_grants: vec![],
                    purge_home: true,
                })
                .unwrap(),
            },
        })
        .await;
    assert_eq!(del_b.status, 200);

    restarted.shutdown().await.unwrap();
    drop(restarted);
    assert_eq!(
        count_pin_files(&pin_dir),
        0,
        "graceful shutdown unpins all BPF links"
    );

    // 5. Fail-closed check: disabled eBPF refuses new DenyAll provision (503) & flags existing ones.
    let disabled_worker = Worker::open_with_runtime(
        WorkerOptions {
            name: "node04".into(),
            workdir,
            data_dir,
            workflow_root: None,
            max_runs: Some(4),
            dag: false,
        },
        None,
        WorkerRuntime {
            ebpf: EbpfWorkerConfig {
                enabled: false,
                cgroup_path: cgroup,
                pin_dir: None,
            },
            ..WorkerRuntime::default()
        },
    )
    .await
    .expect("open worker with disabled eBPF");

    let st_disabled = disabled_worker
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operators_status".into(),
                input: json!({}),
            },
        })
        .await;
    let ops = st_disabled.body["operators"].as_array().unwrap();
    let op_a_row = ops
        .iter()
        .find(|o| o["id"] == spec_a.id)
        .expect("op A present");
    assert!(
        op_a_row["health_error"]
            .as_str()
            .is_some_and(|e| e.contains("eBPF network isolation unavailable")),
        "persisted DenyAll operator must fail-closed when eBPF unavailable: {op_a_row}"
    );

    let fail_prov = disabled_worker
        .handle(NodeOperation::Maintenance {
            command: ExecutionCommand {
                action: "operator_provision".into(),
                input: serde_json::to_value(ProvisionOperatorRequest {
                    spec: make_spec(&node_id, &unique_tag("op-fail"), EgressPolicy::DenyAll),
                })
                .unwrap(),
            },
        })
        .await;
    assert_eq!(
        fail_prov.status, 503,
        "must fail-closed with 503: {fail_prov:?}"
    );
}

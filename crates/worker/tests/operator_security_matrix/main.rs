//! End-to-end Cross-Operator Security Acceptance Matrix (06-2) on real Linux 6.8:
//! 1. Identity & Concurrency: built-in `root` (`uid=0`) vs persistent `alice` & `bob`
//!    (`uid_alice != uid_bob`), plus `?operator_id=` dialog isolation.
//! 2. Filesystem DAC + POSIX ACL: self workspace RW, cross-home/`/root`/`runtime.db`/
//!    `.opencoder/config.json` denied, `ro_paths` read-only, `rw_paths` read-write.
//! 3. Privilege Escalation & Env Scrub: `NoNewPrivs=1`, `CapEff=0`, `su`/`sudo` fail,
//!    host daemon tokens never leak into Operator process env.
//! 4. eBPF L4 + L7 Isolation (ZERO iptables/nftables): `DenyAll` TCP/UDP/ICMP `EPERM`,
//!    live PATCH hot-update to `Enforced` (SSRF + QUIC block), `root` exemption,
//!    live `GET /api/nodes/:id/operators/:op/status` telemetry & audit stream,
//!    and verified zero changes to host `iptables-save`.
#![cfg(target_os = "linux")]

mod support;

use opencoder_llm::{CompletedToolCall, LlmEvent, MockChatClient};
use opencoder_node::fleet::NodeService;
use opencoder_worker::{EbpfWorkerConfig, Worker, WorkerOptions, WorkerRuntime};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use support::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cross_operator_identity_fs_hardening_and_ebpf_security_matrix() {
    if !root_and_ebpf_ready() {
        return;
    }

    let iptables_before = iptables_snapshot();
    let _daemon_secrets = ScopedEnv::set(&[
        ("OPENCODER_SERVER_TOKEN", "matrix-secret-server-token"),
        ("OPENCODER_ADMIN_TOKEN", "matrix-secret-admin-token"),
        ("SSH_AUTH_SOCK", "/root/.ssh/matrix-agent.sock"),
    ]);

    let dir = tempfile::tempdir().unwrap();
    let _cfg_scope = opencoder_core::config::scoped_config_home(dir.path().join("cfg-home"));
    let global_cfg = opencoder_core::Config::global_config_path().unwrap();
    std::fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    std::fs::write(&global_cfg, r#"{"context_limit":1000000}"#).unwrap();

    // Shared POSIX ACL dirs owned by root (0700) so only ACL-granted users can enter.
    let shared_root = PathBuf::from(format!("/tmp/{}", unique_tag("oc-acl")));
    let ro_dir = shared_root.join("shared-ro");
    let rw_dir = shared_root.join("shared-rw");
    std::fs::create_dir_all(&ro_dir).unwrap();
    std::fs::create_dir_all(&rw_dir).unwrap();
    std::fs::set_permissions(&shared_root, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&rw_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(ro_dir.join("notice.txt"), "RO_OK").unwrap();
    std::fs::set_permissions(
        ro_dir.join("notice.txt"),
        std::fs::Permissions::from_mode(0o640),
    )
    .unwrap();
    std::fs::write(rw_dir.join("seed.txt"), "RW_SEED").unwrap();
    std::fs::set_permissions(
        rw_dir.join("seed.txt"),
        std::fs::Permissions::from_mode(0o660),
    )
    .unwrap();

    let alice = unique_tag("op-a");
    let bob = unique_tag("op-b");
    let _users_guard = UserCleanup(vec![alice.clone(), bob.clone()]);

    let tag = unique_tag("mtx062");
    let cgroup = PathBuf::from(format!("/sys/fs/cgroup/opencoder-{tag}"));
    let pin_dir = PathBuf::from(format!("/sys/fs/bpf/opencoder-{tag}"));
    std::fs::create_dir(&cgroup).unwrap();
    let _cg_guard = CgroupPinCleanup {
        cgroup: cgroup.clone(),
        pin_dir: pin_dir.clone(),
    };

    let node_data = dir.path().join("node-v2");
    let runtime_db = node_data.join("runtime.db");
    let root_report = dir.path().join("root-report.txt");
    let alice_report = PathBuf::from(format!("/home/{alice}/workspace/alice-report.txt"));
    let bob_report = PathBuf::from(format!("/home/{bob}/workspace/bob-report.txt"));

    let root_cmd = format!(
        "printf 'ID=%s\\n' \"$(id -u):$(id -un)\" > '{}'",
        root_report.display()
    );
    let alice_cmd =
        build_alice_audit_cmd(&alice, &bob, &runtime_db, &ro_dir, &rw_dir, &alice_report);
    let bob_cmd = build_bob_audit_cmd(&alice, &ro_dir, &rw_dir, &bob_report);

    let tool_turn = |id: &str, cmd: String| {
        vec![LlmEvent::Completed {
            text: String::new(),
            usage: None,
            tool_calls: vec![CompletedToolCall {
                id: id.into(),
                name: "bash".into(),
                input: json!({"command": cmd}),
            }],
        }]
    };
    let done_turn = || {
        vec![LlmEvent::Completed {
            text: "matrix step ok".into(),
            tool_calls: vec![],
            usage: None,
        }]
    };

    let client = Arc::new(
        MockChatClient::new()
            .push_script(tool_turn("m-root", root_cmd))
            .push_script(done_turn())
            .push_script(tool_turn("m-alice", alice_cmd))
            .push_script(done_turn())
            .push_script(tool_turn("m-bob", bob_cmd))
            .with_default(done_turn()),
    );

    let state = opencoder_control::new_state(
        dir.path().join("server-work"),
        dir.path().join("server-v2"),
        Some(client.clone()),
    )
    .await
    .unwrap();
    let app = opencoder_control::build_app(state.clone(), None, false);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app.clone()).await.unwrap() });
    let app = opencoder_control::build_app(state.clone(), None, false);

    let node_work = dir.path().join("node04-work");
    std::fs::create_dir_all(node_work.join(".opencoder")).unwrap();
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
            workdir: node_work,
            data_dir: node_data.clone(),
            workflow_root: None,
            max_runs: Some(4),
            dag: false,
        },
        Some(client),
        rt_cfg,
    )
    .await
    .expect("open worker with eBPF");
    let node_id = worker.registration().id;
    let service: Arc<dyn NodeService> = Arc::new(worker.clone());
    let channel =
        tokio::spawn(async move { opencoder_node::fleet::run(&url, "test", service).await });

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let res = api_call(&app, "GET", "/api/nodes", Value::Null).await;
            if res.body["nodes"].as_array().is_some_and(|rows| {
                rows.iter().any(|r| {
                    r["id"] == node_id && r["online"] == true && r["snapshot"]["ready"] == true
                })
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("node online");

    // Create alice (DenyAll + ro/rw ACLs) and bob (Full, no ACLs).
    let alice_res = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({
            "name": alice,
            "linux_username": alice,
            "path_grants": [
                {"path": ro_dir, "mode": "ro"},
                {"path": rw_dir, "mode": "rw"}
            ],
            "egress_policy": {"mode": "deny_all"}
        }),
    )
    .await;
    assert_eq!(alice_res.status, 200, "{alice_res:?}");
    let alice_id = alice_res.body["id"].as_str().unwrap().to_owned();
    let alice_uid = alice_res.body["uid"].as_u64().unwrap() as u32;

    let bob_res = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({"name": bob, "linux_username": bob, "egress_policy": {"mode": "full"}}),
    )
    .await;
    assert_eq!(bob_res.status, 200, "{bob_res:?}");
    let bob_id = bob_res.body["id"].as_str().unwrap().to_owned();
    let bob_uid = bob_res.body["uid"].as_u64().unwrap() as u32;
    assert_ne!(alice_uid, 0);
    assert_ne!(bob_uid, 0);
    assert_ne!(alice_uid, bob_uid);

    // Pillar 1–3: execute sessions under root, alice, bob and verify dialog isolation.
    let root_op_id = format!("op-root-{node_id}");
    let s_root = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({"node_id": node_id, "operator_id": root_op_id, "prompt": "id"}),
    )
    .await;
    assert_eq!(s_root.status, 200, "{s_root:?}");
    let sid_root = s_root.body["id"].as_str().unwrap().to_owned();
    wait_idle(&worker, &sid_root).await;

    let s_alice = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({"node_id": node_id, "operator_id": alice_id, "prompt": "audit alice"}),
    )
    .await;
    assert_eq!(s_alice.status, 200, "{s_alice:?}");
    let sid_alice = s_alice.body["id"].as_str().unwrap().to_owned();
    wait_idle(&worker, &sid_alice).await;

    let s_bob = api_call(
        &app,
        "POST",
        "/api/sessions",
        json!({"node_id": node_id, "operator_id": bob_id, "prompt": "audit bob"}),
    )
    .await;
    assert_eq!(s_bob.status, 200, "{s_bob:?}");
    let sid_bob = s_bob.body["id"].as_str().unwrap().to_owned();
    wait_idle(&worker, &sid_bob).await;

    assert_eq!(
        std::fs::read_to_string(&root_report).unwrap().trim(),
        "ID=0:root"
    );
    let a_txt = std::fs::read_to_string(&alice_report).unwrap();
    for want in [
        format!("UID={alice_uid}\n"),
        format!("UNAME={alice}\n"),
        "SELF_W=ok\n".into(),
        "BOB_DENY=ok\n".into(),
        "ROOT_DENY=ok\n".into(),
        "DB_DENY=ok\n".into(),
        "CFG_DENY=ok\n".into(),
        "HOST_CFG_DENY=ok\n".into(),
        "RO_READ=ok\n".into(),
        "RO_WRITE_DENY=ok\n".into(),
        "RW_OK=ok\n".into(),
        "NNP=1\n".into(),
        "CAPEFF=0000000000000000\n".into(),
        "ENV_LEAK=ok\n".into(),
    ] {
        assert!(
            a_txt.contains(&want),
            "missing {want:?} in alice report:\n{a_txt}"
        );
    }
    assert!(!a_txt.contains("SU_RC=0\n"), "su must fail:\n{a_txt}");
    assert!(!a_txt.contains("SUDO_RC=0\n"), "sudo must fail:\n{a_txt}");

    let b_txt = std::fs::read_to_string(&bob_report).unwrap();
    for want in [
        format!("UID={bob_uid}\n"),
        format!("UNAME={bob}\n"),
        "ALICE_DENY=ok\n".into(),
        "RO_DENY=ok\n".into(),
        "RW_DENY=ok\n".into(),
    ] {
        assert!(
            b_txt.contains(&want),
            "missing {want:?} in bob report:\n{b_txt}"
        );
    }

    let alice_dialogs = api_call(
        &app,
        "GET",
        &format!("/api/sessions?operator_id={alice_id}"),
        Value::Null,
    )
    .await;
    let alice_sids: Vec<&str> = alice_dialogs.body["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["id"].as_str())
        .collect();
    assert!(alice_sids.contains(&sid_alice.as_str()));
    assert!(!alice_sids.contains(&sid_bob.as_str()));
    assert!(!alice_sids.contains(&sid_root.as_str()));

    // Pillar 4: eBPF DenyAll -> PATCH Enforced (SSRF + QUIC) -> root exempt -> status audit.
    assert_eq!(
        cgroup_net_probe(&cgroup, alice_uid, PY_DENY_ALL_PROBE),
        format!("ERR:{0},ERR:{0},ERR:{0}", libc::EPERM)
    );

    let patched = api_call(
        &app,
        "PATCH",
        &format!("/api/nodes/{node_id}/operators/{alice_id}"),
        json!({
            "egress_policy": {
                "mode": "enforced",
                "l4": {
                    "cidrs": ["192.0.2.0/24"],
                    "ports": [{"start": 443, "end": 443}],
                    "proto": "tcp",
                    "allow_dns": true,
                    "block_private_ssrf": true,
                    "block_quic": true
                },
                "l7": [{
                    "hosts": ["allowed.opencoder.test"],
                    "methods": ["GET"],
                    "path_prefixes": ["/allowed"],
                    "protocols": ["http1", "http2"],
                    "tls_mode": "sni_only"
                }]
            }
        }),
    )
    .await;
    assert_eq!(patched.status, 200, "{patched:?}");

    assert_eq!(
        cgroup_net_probe(&cgroup, alice_uid, PY_SSRF_QUIC_PROBE),
        format!("ERR:{0},ERR:{0}", libc::EPERM)
    );
    assert!(!cgroup_net_probe(&cgroup, 0, PY_SSRF_QUIC_PROBE)
        .ends_with(&format!("ERR:{}", libc::EPERM)));

    tokio::time::sleep(Duration::from_millis(120)).await;
    let status = api_call(
        &app,
        "GET",
        &format!("/api/nodes/{node_id}/operators/{alice_id}/status"),
        Value::Null,
    )
    .await;
    assert_eq!(status.status, 200, "{status:?}");
    assert_eq!(status.body["ebpf_health"]["driver"], "ebpf-co-re-aya");
    assert_eq!(
        status.body["ebpf_health"]["attached_hooks"]
            .as_array()
            .unwrap()
            .len(),
        10
    );
    assert!(
        status.body["ebpf_health"]["l7_proxy_port"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
    assert!(
        status.body["audit_stats"]["denied"].as_u64().unwrap_or(0) >= 3,
        "{status:?}"
    );
    assert!(!status.body["recent_audit_events"]
        .as_array()
        .unwrap()
        .is_empty());

    assert_eq!(
        api_call(
            &app,
            "DELETE",
            &format!("/api/nodes/{node_id}/operators/{root_op_id}"),
            Value::Null
        )
        .await
        .status,
        400
    );
    assert_eq!(
        api_call(
            &app,
            "DELETE",
            &format!("/api/nodes/{node_id}/operators/{alice_id}?purge_home=true"),
            Value::Null
        )
        .await
        .status,
        200
    );
    assert_eq!(
        api_call(
            &app,
            "DELETE",
            &format!("/api/nodes/{node_id}/operators/{bob_id}?purge_home=true"),
            Value::Null
        )
        .await
        .status,
        200
    );

    // Zero iptables mutations throughout the entire security matrix!
    assert_eq!(
        iptables_before,
        iptables_snapshot(),
        "iptables must remain untouched"
    );

    let _ = std::fs::remove_dir_all(&shared_root);
    channel.abort();
    server.abort();
}

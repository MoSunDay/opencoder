//! Server-backed E2E tests for `opencoder-cli operators` and `--operator`
//! on `session create` / `exec create` against a real `opencoder-control`
//! server and connected WebSocket node (`opencoder_node::fleet::run`).
#![allow(dead_code)]

mod server_local_defs;

#[path = "../../control/tests/e2e/support/node.rs"]
mod mock_node;

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use mock_node::MockNode;
use opencoder_node::fleet::NodeService;
use serde_json::{json, Value};
use server_local_defs::{api_get, assert_ok, cli, Server, TOKEN};
use tokio::task::JoinHandle;

const NODE_ID: &str = "node-ctl-op";

struct NodeHarness {
    server: Server,
    node: Arc<MockNode>,
    link: JoinHandle<()>,
}

impl NodeHarness {
    async fn new() -> Self {
        let server = Server::new(None).await;
        let node = MockNode::new(NODE_ID);
        let link = {
            let remote = server.base.clone();
            let service: Arc<dyn NodeService> = node.clone();
            tokio::spawn(async move {
                let _ = opencoder_node::fleet::run(&remote, TOKEN, service).await;
            })
        };
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                assert!(!link.is_finished(), "node channel exited");
                let nodes = api_get(&server, "/api/nodes").await;
                let ready = nodes["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|n| n["id"] == NODE_ID && n["online"] == true && n["snapshot"]["ready"] == true);
                if ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("node online within 20s");
        Self { server, node, link }
    }
}

impl Drop for NodeHarness {
    fn drop(&mut self) {
        self.link.abort();
    }
}

fn run_bin(base: &str, token: &str, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_opencoder-cli"))
        .args(["--server", base, "--token", token])
        .args(args)
        .output()
        .expect("spawn opencoder-cli");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn operators_cli_full_lifecycle_and_session_exec_binding_e2e() {
    let h = NodeHarness::new().await;
    let s = &h.server;
    let dir = tempfile::tempdir().unwrap();

    // 1. Built-in root is visible through both fleet-wide and node-scoped list/get.
    assert_ok(s, &["operators", "list"]).await;
    assert_ok(s, &["operators", "list", "--node", NODE_ID]).await;
    assert_ok(s, &["operators", "get", NODE_ID, "root"]).await;

    // 2. Create `developer` Operator via @spec.json with ACL + eBPF L4/L7 policy.
    h.node.set_maintenance(
        "operator_provision",
        200,
        json!({"uid": 1055, "gid": 1055, "home_dir": "/home/dev-ctl"}),
    );
    let spec_file = dir.path().join("dev-spec.json");
    std::fs::write(
        &spec_file,
        serde_json::to_string(&json!({
            "name": "developer",
            "linux_username": "dev-ctl",
            "path_grants": [{"path": "/data", "mode": "rw"}, {"path": "/data2", "mode": "ro"}],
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
                    "hosts": ["api.example.com"],
                    "methods": ["GET"],
                    "path_prefixes": ["/v1/"],
                    "protocols": ["http1", "http2"],
                    "tls_mode": "sni_only"
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let spec_arg = format!("@{}", spec_file.display());
    assert_ok(s, &["operators", "create", NODE_ID, "--json", &spec_arg]).await;

    let created = api_get(s, &format!("/api/nodes/{NODE_ID}/operators/developer")).await;
    let dev_id = created["id"].as_str().expect("developer id").to_owned();
    assert_eq!(created["linux_username"], "dev-ctl");
    assert_eq!(created["uid"], 1055);
    assert_eq!(created["path_grant_count"], 2);
    assert_eq!(created["egress_mode"], "enforced");

    // 3. Patch `developer` hot-updates path_grants and egress_policy to `full`.
    h.node
        .set_maintenance("operator_update", 200, json!({"ok": true}));
    let patch_file = dir.path().join("dev-patch.json");
    std::fs::write(
        &patch_file,
        serde_json::to_string(&json!({
            "path_grants": [{"path": "/data", "mode": "rw"}, {"path": "/data2", "mode": "rw"}],
            "egress_policy": {"mode": "full"}
        }))
        .unwrap(),
    )
    .unwrap();
    let patch_arg = format!("@{}", patch_file.display());
    assert_ok(
        s,
        &["operators", "patch", NODE_ID, &dev_id, "--json", &patch_arg],
    )
    .await;
    let patched = api_get(s, &format!("/api/nodes/{NODE_ID}/operators/{dev_id}")).await;
    assert_eq!(patched["egress_mode"], "full");
    assert_eq!(patched["path_grants"][1]["mode"], "rw");

    // 4. `operators status` relays live node eBPF telemetry through process boundary.
    h.node.set_maintenance(
        "operator_status",
        200,
        json!({
            "id": dev_id,
            "uid": 1055,
            "ebpf_health": {
                "driver": "ebpf-co-re-aya",
                "btf_available": true,
                "cgroup_v2": true,
                "attached_hooks": ["cgroup/connect4", "cgroup_skb/egress"],
                "l7_proxy_port": 41991
            }
        }),
    );
    let (code, stdout, stderr) = run_bin(&s.base, TOKEN, &["operators", "status", NODE_ID, "developer"]);
    assert_eq!(code, 0, "stderr={stderr}");
    let status_json: Value = serde_json::from_str(&stdout).expect("valid status JSON");
    assert_eq!(status_json["ebpf_health"]["driver"], "ebpf-co-re-aya");
    assert_eq!(status_json["ebpf_health"]["l7_proxy_port"], 41991);

    // Bad token returns exit code 2 (auth contract).
    let (auth_code, _, _) = run_bin(&s.base, "wrong-token", &["operators", "list"]);
    assert_eq!(auth_code, 2);

    // 5. `session create --operator` & `exec create --operator` freeze & bind operator_id.
    let (sc, s_out, s_err) = run_bin(
        &s.base,
        TOKEN,
        &[
            "session",
            "create",
            "--json",
            &format!(r#"{{"node_id":"{NODE_ID}","prompt":"hello dev"}}"#),
            "--operator",
            &dev_id,
        ],
    );
    assert_eq!(sc, 0, "stderr={s_err}");
    let s_json: Value = serde_json::from_str(&s_out).unwrap();
    let sid = s_json["id"].as_str().unwrap().to_owned();
    assert_eq!(s_json["operator_id"], dev_id);
    let frozen_s = s.state.fleet.assignment(&sid).await.unwrap().unwrap();
    assert_eq!(frozen_s.operator_spec().unwrap().unwrap().id, dev_id);

    assert_ok(
        s,
        &[
            "exec",
            "create",
            "--json",
            &format!(
                r#"{{"id":"operator-cli-e2e-1","kind":"operator","node_id":"{NODE_ID}","input":{{"prompt":"via exec"}}}}"#
            ),
            "--operator",
            &dev_id,
        ],
    )
    .await;
    let frozen_e = s
        .state
        .fleet
        .assignment("operator-cli-e2e-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(frozen_e.operator_spec().unwrap().unwrap().id, dev_id);

    // Clear active statuses so deletion guard permits clean teardown.
    h.node.set_command(&sid, "http", 200, json!({"deleted": true}));
    assert_ok(s, &["session", "delete", &sid]).await;
    s.state
        .fleet
        .delete_session_index("operator-cli-e2e-1")
        .await
        .unwrap();

    // 6. Built-in root delete rejected (exit 4); custom delete --purge-home succeeds.
    assert_eq!(
        cli(s, TOKEN, &["operators", "delete", NODE_ID, "root"]).await,
        4
    );
    h.node
        .set_maintenance("operator_delete", 200, json!({"deleted": true}));
    assert_ok(
        s,
        &["operators", "delete", NODE_ID, &dev_id, "--purge-home"],
    )
    .await;
    let after = api_get(s, &format!("/api/nodes/{NODE_ID}/operators")).await;
    let names: Vec<&str> = after["operators"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["name"].as_str())
        .collect();
    assert_eq!(names, vec!["root"]);
}

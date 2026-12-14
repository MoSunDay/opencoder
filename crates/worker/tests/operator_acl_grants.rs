//! Real Linux integration tests for declarative Operator POSIX ACL grants
//! (`ro_paths` / `rw_paths`), parent traverse `--x`, diff revocation, downgrade,
//! delete cleanup, and symlink/system-root refusal (03-3).
#![cfg(target_os = "linux")]

use opencoder_core::fleet::RpcReply;
use opencoder_core::platform::RunAsIdentity;
use opencoder_core::ToolContext;
use opencoder_llm::{LlmEvent, MockChatClient};
use opencoder_node::fleet::NodeService;
use opencoder_worker::linux_identity::persistent_user;
use opencoder_worker::{Worker, WorkerOptions};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

fn root_only_with_setfacl() -> bool {
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("skipping: POSIX ACL tests require root");
        return false;
    }
    if !Path::new("/usr/bin/setfacl").is_file() && !Path::new("/bin/setfacl").is_file() {
        eprintln!("skipping: setfacl unavailable");
        return false;
    }
    true
}

fn unique_user(tag: &str) -> String {
    let suffix = ulid::Ulid::new().to_string().to_ascii_lowercase();
    format!("op-{tag}-{}", &suffix[suffix.len() - 8..])
}

struct UserCleanup {
    username: String,
    home: PathBuf,
}

impl UserCleanup {
    fn new(username: impl Into<String>) -> Self {
        let username = username.into();
        let home = PathBuf::from(format!("/home/{username}"));
        Self { username, home }
    }
}

impl Drop for UserCleanup {
    fn drop(&mut self) {
        if let Some(entry) = persistent_user::os::passwd_entry(&self.username) {
            let _ = persistent_user::os::terminate_uid_processes(entry.uid);
        }
        let _ = std::process::Command::new("userdel")
            .args(["-r", &self.username])
            .output();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

async fn api_call(app: &axum::Router, method: &str, path: &str, body: Value) -> RpcReply {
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
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    RpcReply { status, body }
}

fn getfacl_output(path: &Path) -> String {
    let out = std::process::Command::new("getfacl")
        .args(["-p", &path.display().to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test]
async fn posix_acl_ro_rw_grants_traverse_downgrade_revoke_and_symlink_guards() {
    if !root_only_with_setfacl() {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let _config_scope = opencoder_core::config::scoped_config_home(dir.path().join("config-home"));
    let global_cfg = opencoder_core::Config::global_config_path().unwrap();
    std::fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    std::fs::write(&global_cfg, r#"{"context_limit":1000000}"#).unwrap();

    // Shared data tree under a private 0700 parent to verify traverse-only `--x` parent ACL!
    let shared_root = tempfile::tempdir().unwrap();
    let private_parent = shared_root.path().join("org-private");
    let ro_dir = private_parent.join("ro-repo");
    let rw_dir = private_parent.join("rw-collab");
    std::fs::create_dir_all(&ro_dir).unwrap();
    std::fs::create_dir_all(&rw_dir).unwrap();
    std::fs::set_permissions(shared_root.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&private_parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&rw_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    let ro_file = ro_dir.join("spec.txt");
    let rw_file = rw_dir.join("notes.txt");
    std::fs::write(&ro_file, "readonly-content").unwrap();
    std::fs::write(&rw_file, "initial-notes").unwrap();
    std::fs::set_permissions(&ro_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::set_permissions(&rw_file, std::fs::Permissions::from_mode(0o600)).unwrap();

    // Symlink pointing at /etc to prove canonicalization rejects symlink escapes!
    let evil_link = shared_root.path().join("link-to-etc");
    std::os::unix::fs::symlink("/etc", &evil_link).unwrap();

    let client = Arc::new(
        MockChatClient::new().with_default(vec![LlmEvent::Completed {
            text: "ok".into(),
            tool_calls: vec![],
            usage: None,
        }]),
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
    let server_app = app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, server_app).await.unwrap() });

    let node_workdir = dir.path().join("node04-work");
    let node_data = dir.path().join("node-v2");
    std::fs::create_dir_all(node_workdir.join(".opencoder")).unwrap();
    let node = Worker::open(
        WorkerOptions {
            name: "node04".into(),
            workdir: node_workdir,
            data_dir: node_data.clone(),
            workflow_root: None,
            max_runs: Some(4),
            dag: false,
        },
        Some(client),
    )
    .await
    .unwrap();
    let node_id = node.registration().id;
    let service: Arc<dyn NodeService> = Arc::new(node.clone());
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
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("node ready");

    // 1. Forbidden grant targets (symlink -> /etc, node-v2) are hard-rejected with 400 BEFORE useradd.
    let bad_user = unique_user("badacl");
    let _bad_guard = UserCleanup::new(&bad_user);
    for forbidden_target in [
        evil_link.display().to_string(),
        node_data.display().to_string(),
    ] {
        let res = api_call(
            &app,
            "POST",
            &format!("/api/nodes/{node_id}/operators"),
            json!({
                "name": bad_user,
                "linux_username": bad_user,
                "path_grants": [{"path": forbidden_target, "mode": "ro"}],
            }),
        )
        .await;
        assert_eq!(res.status, 400, "forbidden target must return 400: {res:?}");
        assert!(persistent_user::os::passwd_entry(&bad_user).is_none());
    }

    // 2. Provision Operator with ro_dir (ro) + rw_dir (rw).
    let username = unique_user("acl");
    let _guard = UserCleanup::new(&username);
    let created = api_call(
        &app,
        "POST",
        &format!("/api/nodes/{node_id}/operators"),
        json!({
            "name": username,
            "linux_username": username,
            "path_grants": [
                {"path": ro_dir.display().to_string(), "mode": "ro"},
                {"path": rw_dir.display().to_string(), "mode": "rw"},
            ],
            "egress_policy": {"mode": "deny_all"},
        }),
    )
    .await;
    assert_eq!(created.status, 200, "{created:?}");
    let op_id = created.body["id"].as_str().unwrap().to_owned();
    let uid = created.body["uid"].as_u64().unwrap() as u32;
    let gid = created.body["gid"].as_u64().unwrap() as u32;

    let mut reg = opencoder_session::tools::registry();
    let run_as = RunAsIdentity {
        uid,
        gid,
        groups: vec![gid],
        username: Some(username.clone()),
    };
    opencoder_session::tools::bind_shell_identity(&mut reg, Some(&run_as));
    let ctx = ToolContext {
        session_id: "acl-test".into(),
        message_id: "m1".into(),
        agent: "act".into(),
        working_dir: PathBuf::from(format!("/home/{username}/workspace")),
        max_output: 16384,
        proxy: None,
        tools_path: None,
        extra_env: vec![],
    };

    // 3. Verify RO readable & NOT writable; RW readable & writable; parent traverse-only (no ls)!
    let ro_read = reg["read"]
        .execute(json!({"path": ro_file.display().to_string()}), &ctx)
        .await
        .unwrap();
    assert!(
        !ro_read.is_error && ro_read.content.contains("readonly-content"),
        "{ro_read:?}"
    );

    let ro_edit = reg["edit"]
        .execute(
            json!({"path": ro_file.display().to_string(), "old_string": "readonly", "new_string": "hacked"}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(ro_edit.is_error, "ro_dir must reject writes: {ro_edit:?}");

    let rw_edit = reg["edit"]
        .execute(
            json!({"path": rw_file.display().to_string(), "old_string": "initial", "new_string": "edited"}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(!rw_edit.is_error, "rw_dir must allow writes: {rw_edit:?}");
    assert_eq!(std::fs::read_to_string(&rw_file).unwrap(), "edited-notes");

    let bash_new = reg["bash"]
        .execute(
            json!({"command": format!("printf 'created-by-op' > '{}/created.txt'", rw_dir.display())}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(
        !bash_new.is_error,
        "rw_dir must allow creating files: {bash_new:?}"
    );
    assert!(getfacl_output(&rw_dir).contains(&format!("default:user:{username}:rwx")));

    let parent_ls = reg["ls"]
        .execute(json!({"path": private_parent.display().to_string()}), &ctx)
        .await
        .unwrap();
    assert!(
        parent_ls.is_error,
        "private parent must stay traverse-only (--x): {parent_ls:?}"
    );

    // 4. PATCH: revoke ro_dir and downgrade rw_dir -> ro!
    let patched = api_call(
        &app,
        "PATCH",
        &format!("/api/nodes/{node_id}/operators/{op_id}"),
        json!({"path_grants": [{"path": rw_dir.display().to_string(), "mode": "ro"}]}),
    )
    .await;
    assert_eq!(patched.status, 200, "{patched:?}");

    let ro_revoked = reg["read"]
        .execute(json!({"path": ro_file.display().to_string()}), &ctx)
        .await
        .unwrap();
    assert!(
        ro_revoked.is_error,
        "revoked ro_dir must immediately lose access: {ro_revoked:?}"
    );

    let rw_now_ro_read = reg["read"]
        .execute(json!({"path": rw_file.display().to_string()}), &ctx)
        .await
        .unwrap();
    assert!(!rw_now_ro_read.is_error && rw_now_ro_read.content.contains("edited-notes"));

    let rw_now_ro_edit = reg["edit"]
        .execute(
            json!({"path": rw_file.display().to_string(), "old_string": "edited", "new_string": "again"}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(
        rw_now_ro_edit.is_error,
        "downgraded rw->ro must reject writes: {rw_now_ro_edit:?}"
    );

    // 5. Delete operator -> revokes remaining rw_dir ACL and parent `--x` traverse ACL cleanly!
    let deleted = api_call(
        &app,
        "DELETE",
        &format!("/api/nodes/{node_id}/operators/{op_id}?purge_home=true"),
        Value::Null,
    )
    .await;
    assert_eq!(deleted.status, 200, "{deleted:?}");
    assert!(!getfacl_output(&rw_dir).contains(&format!("user:{username}:")));
    assert!(!getfacl_output(&private_parent).contains(&format!("user:{username}:")));

    channel.abort();
    server.abort();
}

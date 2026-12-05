#![cfg(unix)]
//! MCP client teardown: dropping (or closing) a client must release its child
//! process.
//!
//! Regression test for the reader-task leak: the background reader used to
//! hold the only strong `Arc` to the client, so a dropped client (failed
//! handshake, removed server, cleaned-up session) never dropped the transport
//! and the child outlived the session. The reader now holds a `Weak` handle
//! and exits on the client's shutdown signal, closing the transport.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use opencoder_session::mcp::client::McpClient;
use opencoder_session::mcp::transport::StdioTransport;

/// Spawn an idle server that records its pid and then sleeps: the handshake
/// is never answered, so the only way the process can exit is the client
/// teardown under test. `exec` keeps the sleeping process on the recorded
/// pid (no forked grandchild to outlive the kill).
async fn spawn_idle_server(pidfile: &Path) -> (std::sync::Arc<McpClient>, i32) {
    let script = format!("echo $$ > '{}'; exec sleep 1000", pidfile.display());
    let transport = StdioTransport::spawn("sh", &["-c".into(), script], &HashMap::new())
        .expect("spawn idle server");
    let client = McpClient::new(std::sync::Arc::new(transport));
    let pid = wait_for_pid(pidfile).await;
    (client, pid)
}

/// Poll the pidfile the fixture writes on startup.
async fn wait_for_pid(pidfile: &Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(pidfile) {
            if let Ok(pid) = text.trim().parse::<i32>() {
                return pid;
            }
        }
        assert!(
            Instant::now() < deadline,
            "fixture server never reported its pid"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `kill(pid, 0)` only probes existence (no signal is delivered). The
/// transport's close does kill + wait, so a torn-down child is reaped and
/// reports ESRCH rather than lingering as a zombie.
fn process_alive(pid: i32) -> bool {
    // SAFETY: signal 0 performs a permission/existence check only.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Wait for the child to be gone; returns whether it exited in time.
async fn wait_for_exit(pid: i32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if !process_alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    !process_alive(pid)
}

/// Dropping the last client handle must kill the idle child within ~1s: the
/// reader task may not keep the transport (and its process) alive.
#[tokio::test]
async fn dropping_client_kills_idle_child() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("pid");
    let (client, pid) = spawn_idle_server(&pidfile).await;
    assert!(
        process_alive(pid),
        "fixture server must be running before the drop"
    );

    drop(client);

    assert!(
        wait_for_exit(pid).await,
        "child {pid} outlived the dropped MCP client"
    );
}

/// The explicit teardown path must kill the child even though the client
/// handle itself is still alive (tool wrappers may hold `Arc` clones).
#[tokio::test]
async fn closing_client_kills_idle_child() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("pid");
    let (client, pid) = spawn_idle_server(&pidfile).await;
    assert!(
        process_alive(pid),
        "fixture server must be running before close()"
    );

    client.close().await;

    assert!(
        wait_for_exit(pid).await,
        "child {pid} outlived an explicit MCP client close()"
    );
}

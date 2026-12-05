//! MCP sync lifecycle: retry accounting for failed servers, teardown when
//! everything is disabled (pool sync and the turn-entry registry build), and
//! the cleanup/sync race.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use opencoder_core::config::McpServerConfig;
use opencoder_core::{Config, resolve_agent};
use opencoder_llm::{ChatStream, LlmEvent, MockChatClient, Usage};
use opencoder_session::mcp::{self, ConnStatus};
use opencoder_session::{SessionState, run};
use opencoder_store::{SessionMeta, Store, TursoStore};

/// Resolve the path to the mock MCP server binary built by cargo.
fn mock_server_path() -> PathBuf {
    // CARGO_BIN_EXE_mcp_mock_server is set when running via `cargo test`.
    PathBuf::from(
        std::env::var("CARGO_BIN_EXE_mcp_mock_server")
            .expect("CARGO_BIN_EXE_mcp_mock_server not set"),
    )
}

/// Build a config pointing at the mock server.
fn mock_server_config() -> McpServerConfig {
    McpServerConfig {
        enabled: true,
        command: Some(mock_server_path().to_string_lossy().to_string()),
        args: vec![],
        env: HashMap::new(),
        url: None,
        ..Default::default()
    }
}

/// `sh -c <script>` config: portable fixture driver for one-shot scripts.
fn sh_config(script: impl Into<String>) -> McpServerConfig {
    McpServerConfig {
        enabled: true,
        command: Some("sh".into()),
        args: vec!["-c".into(), script.into()],
        ..Default::default()
    }
}

/// Bug #4: a server whose handshake failed is recorded as `Failed`, but that
/// entry must not count as "already present" — the next sync retries it.
#[tokio::test]
async fn sync_retries_failed_server() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("attempted");
    // The first spawn fails the handshake before it can answer; the retry
    // execs the real mock server.
    let script = format!(
        "if [ -f '{m}' ]; then exec '{srv}'; else touch '{m}'; exit 1; fi",
        m = marker.display(),
        srv = mock_server_path().display()
    );
    let session_id = "mcp-pool-retry-failed";
    let desired = vec![("flaky".to_string(), sh_config(script))];

    mcp::sync(session_id, &desired).await;
    let status = mcp::status_for(session_id);
    assert_eq!(status.len(), 1);
    assert!(
        matches!(status[0].1, ConnStatus::Failed(_)),
        "first attempt must fail: {status:?}"
    );
    assert!(!mcp::has_mcp_tools(session_id));

    // Second sync: the Failed entry must be retried, not skipped.
    mcp::sync(session_id, &desired).await;
    let status = mcp::status_for(session_id);
    assert_eq!(status.len(), 1);
    assert!(
        matches!(status[0].1, ConnStatus::Connected { .. }),
        "Failed server must be retried on the next sync: {status:?}"
    );
    assert!(
        mcp::tools_for(session_id).contains_key("mcp__flaky__echo"),
        "retry must surface the server's tools"
    );

    mcp::cleanup(session_id).await;
    assert!(mcp::status_for(session_id).is_empty());
}

/// Bug #5 (pool half): syncing with an empty desired list tears the existing
/// connections down instead of leaving them registered.
#[tokio::test]
async fn empty_desired_releases_connections() {
    let session_id = "mcp-pool-empty-desired";

    mcp::sync(session_id, &[("mock".to_string(), mock_server_config())]).await;
    assert!(!mcp::status_for(session_id).is_empty());
    assert!(!mcp::tools_for(session_id).is_empty());
    assert!(mcp::has_mcp_tools(session_id));

    mcp::sync(session_id, &[]).await;
    assert!(
        mcp::status_for(session_id).is_empty(),
        "connections survived an empty sync: {:?}",
        mcp::status_for(session_id)
    );
    assert!(mcp::tools_for(session_id).is_empty());
    assert!(!mcp::has_mcp_tools(session_id));

    mcp::cleanup(session_id).await;
}

/// Bug #30: a sync that was connecting while `cleanup` ran must not
/// re-insert the freshly built connections afterwards.
#[tokio::test]
async fn sync_does_not_resurrect_cleaned_session() {
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let gate = dir.path().join("go");
    // The server starts (proving the sync is in its handshake) but only
    // answers once the test releases it — after cleanup has run.
    let script = format!(
        "touch '{}'; while [ ! -f '{}' ]; do sleep 0.05; done; exec '{}'",
        started.display(),
        gate.display(),
        mock_server_path().display()
    );
    let session_id = "mcp-pool-cleaned-mid-sync";
    let desired = vec![("gated".to_string(), sh_config(script))];

    let sync_task = tokio::spawn(async move { mcp::sync(session_id, &desired).await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fixture server never started");

    mcp::cleanup(session_id).await;

    // Release the handshake; the sync completes after the cleanup.
    std::fs::write(&gate, b"").unwrap();
    tokio::time::timeout(Duration::from_secs(20), sync_task)
        .await
        .expect("sync did not finish")
        .unwrap();

    assert!(
        mcp::status_for(session_id).is_empty(),
        "cleaned session was resurrected: {:?}",
        mcp::status_for(session_id)
    );
    assert!(mcp::tools_for(session_id).is_empty());
    assert!(!mcp::has_mcp_tools(session_id));
}

fn done_turn() -> Vec<LlmEvent> {
    vec![LlmEvent::Completed {
        text: "ok".into(),
        tool_calls: vec![],
        usage: Some(Usage::default()),
    }]
}

/// Bug #5 (registry half): the turn-entry registry build must sync even when
/// the config has no enabled servers — otherwise disabling every server
/// leaves the previous connections (and their child processes) alive.
#[tokio::test]
async fn registry_build_without_servers_releases_connections() {
    let session_id = "mcp-registry-empty-desired";
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: session_id.into(),
            agent: Some("act".into()),
            model: Some("m/g".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let mock = Arc::new(MockChatClient::new());
    mock.queue_script(done_turn());
    let dir = tempfile::tempdir().unwrap();
    let mut session = SessionState::new(
        session_id,
        resolve_agent("act").unwrap(),
        Config {
            model: "m/g".into(),
            mcp_servers: HashMap::from([("mock".to_string(), mock_server_config())]),
            ..Config::default()
        },
        mock.clone() as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store.clone())
    .mark_session_created();

    // A real turn builds the registry and connects the server.
    run(&mut session, "hello".into(), |_| {}).await.unwrap();
    assert!(
        !mcp::status_for(session_id).is_empty(),
        "server must be connected by the turn"
    );

    // Disable every server: the next turn's registry build has an empty
    // desired list and must release the old connections.
    session.config.mcp_servers.clear();
    mock.queue_script(done_turn());
    run(&mut session, "hello again".into(), |_| {})
        .await
        .unwrap();
    assert!(
        mcp::status_for(session_id).is_empty(),
        "disabled servers must be released by the empty sync: {:?}",
        mcp::status_for(session_id)
    );
    assert!(!mcp::has_mcp_tools(session_id));

    mcp::cleanup(session_id).await;
}

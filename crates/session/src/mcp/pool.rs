//! Process-global MCP connection pool.
//!
//! Mirrors the "static map keyed by session_id" pattern used elsewhere in the
//! codebase.  Connections live outside `SessionState` so they survive the
//! per-drain rebuild of session state in web mode.
//!
//! The pool uses a `std::sync::Mutex` held only for short, synchronous map
//! operations.  All async work (spawn, initialize, list_tools) happens *before*
//! the guard is acquired.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use opencoder_core::ToolArc;
use opencoder_core::config::McpServerConfig;

use super::client::McpClient;
use super::tool::{build_tools, is_mcp_tool};
use super::transport;

/// Status of a single server connection, for system-prompt injection.
#[derive(Debug, Clone)]
pub enum ConnStatus {
    Connected { tool_count: usize },
    Failed(String),
}

struct McpConnection {
    /// Owned by the connection so the client — and its child process — lives
    /// exactly as long as the pool entry. Dropping the connection drops every
    /// tool wrapper clone, which fires `McpClient`'s shutdown → kill. `None`
    /// only for `Failed` entries, whose real client is closed inside
    /// `connect_server` before the error is recorded.
    client: Option<Arc<McpClient>>,
    tools: Vec<ToolArc>,
    status: ConnStatus,
}

impl McpConnection {
    /// Tear the connection down: close the transport (kill + reap the child)
    /// and drop every tool wrapper. Idempotent per client.
    async fn close(self) {
        if let Some(client) = &self.client {
            client.close().await;
        }
    }
}

#[derive(Default)]
struct McpSession {
    connections: HashMap<String, McpConnection>,
}

#[derive(Default)]
struct McpPool {
    sessions: HashMap<String, McpSession>,
    /// Per-session sync bookkeeping, present only while at least one sync is
    /// between Phase 1 and Phase 3 (bug #30): `cleanup` bumps `epoch` so such
    /// a sync notices in Phase 3 that its target was torn down and drops the
    /// fresh connections instead of resurrecting the pool entry. `inflight`
    /// counts those syncs; the entry disappears when the last one finishes,
    /// so the map never outlives a sync.
    epochs: HashMap<String, SyncEpoch>,
}

#[derive(Default)]
struct SyncEpoch {
    epoch: u64,
    inflight: usize,
}

/// Decrements the session's in-flight count on drop — including when the
/// sync future is cancelled between Phase 1 and Phase 3 (the run future can
/// be dropped on a timeout), which is exactly the case a manual decrement at
/// the end of `sync` would miss.
struct SyncToken(String);

impl Drop for SyncToken {
    fn drop(&mut self) {
        let Ok(mut pool) = MCP_POOL.lock() else {
            return;
        };
        let expired = match pool.epochs.get_mut(&self.0) {
            Some(entry) => {
                entry.inflight = entry.inflight.saturating_sub(1);
                entry.inflight == 0
            }
            None => false,
        };
        if expired {
            pool.epochs.remove(&self.0);
        }
    }
}

/// Global pool: session_id → per-session connection map.
static MCP_POOL: LazyLock<Mutex<McpPool>> = LazyLock::new(|| Mutex::new(McpPool::default()));

/// Synchronise the pool for `session_id` against the desired server list.
///
/// - Removes connections no longer in `desired`.
/// - Connects servers that appear in `desired` but are not yet connected.
/// - Already-connected servers are left untouched (idempotent).
/// - A server that fails to connect is recorded with `ConnStatus::Failed` so
///   it appears in the system prompt; it does **not** block other servers and
///   does **not** block its own retry on the next sync (bug #4).
pub async fn sync(session_id: &str, desired: &[(String, McpServerConfig)]) {
    // Phase 1: Determine adds and removes under a brief lock. Only
    // `Connected` entries count as "current" (bug #4): a `Failed` entry must
    // be retried by the next sync instead of being treated as already present
    // for the rest of the session. Failed entries that left `desired` are
    // still removed (bookkeeping only — no child to tear down).
    let (to_remove, to_add, epoch, token): (
        Vec<String>,
        Vec<(String, McpServerConfig)>,
        u64,
        SyncToken,
    ) = {
        let mut pool = MCP_POOL.lock().unwrap();
        // Register as in-flight and capture the cleanup generation in the
        // same critical section, so a `cleanup` either precedes this sync
        // (fresh epoch, this connect is legitimate) or bumps the epoch after
        // it (Phase 3 aborts).
        let entry = pool.epochs.entry(session_id.to_string()).or_default();
        entry.inflight += 1;
        let token = SyncToken(session_id.to_string());
        let epoch = entry.epoch;
        let session = pool.sessions.get(session_id);
        let connected: HashSet<String> = session
            .map(|s| {
                s.connections
                    .iter()
                    .filter(|(_, c)| matches!(c.status, ConnStatus::Connected { .. }))
                    .map(|(n, _)| n.clone())
                    .collect()
            })
            .unwrap_or_default();
        let present: HashSet<String> = session
            .map(|s| s.connections.keys().cloned().collect())
            .unwrap_or_default();
        let desired_set: HashSet<String> = desired.iter().map(|(n, _)| n.clone()).collect();

        let remove = present.difference(&desired_set).cloned().collect();
        let add = desired
            .iter()
            .filter(|(n, _)| !connected.contains(n))
            .cloned()
            .collect();
        (remove, add, epoch, token)
    };
    // Kept alive until `sync` returns (or is dropped): its Drop decrements
    // the in-flight count and, for the last sync, forgets the epoch entry.
    let _token = token;

    // Phase 2: Connect new servers concurrently (async, outside the lock).
    // A slow or broken server owns its own init timeout — serializing the
    // handshakes would let one cold start gate every other server (and any
    // control command that builds the registry behind it).
    let mut new_conns: Vec<(String, McpConnection)> =
        futures::future::join_all(to_add.into_iter().map(|(name, cfg)| async move {
            match connect_server(&name, &cfg).await {
                Ok(conn) => (name, conn),
                Err(e) => {
                    tracing::warn!(server = %name, error = %e, "MCP server connection failed");
                    (
                        name,
                        McpConnection {
                            // The real client was closed in `connect_server`
                            // before this error was recorded.
                            client: None,
                            tools: vec![],
                            status: ConnStatus::Failed(format!("{e:#}")),
                        },
                    )
                }
            }
        }))
        .await;

    // Phase 3: Apply changes under a brief lock. `cleanup` may have removed
    // the session while Phase 2 was connecting; re-validate the generation
    // first so the fresh entries are dropped instead of resurrecting the
    // torn-down session's connections (bug #30).
    let (removed, aborted) = if to_remove.is_empty() && new_conns.is_empty() {
        // Nothing to apply: a session without enabled servers must not
        // materialise an empty entry in the process-global pool.
        (Vec::new(), false)
    } else {
        let mut pool = MCP_POOL.lock().unwrap();
        if pool.epochs.get(session_id).map(|e| e.epoch).unwrap_or(0) != epoch {
            (Vec::new(), true)
        } else {
            let session = pool.sessions.entry(session_id.to_string()).or_default();
            let removed = to_remove
                .iter()
                .filter_map(|name| session.connections.remove(name))
                .collect::<Vec<_>>();
            for (name, conn) in new_conns.drain(..) {
                session.connections.insert(name, conn);
            }
            // Disabling the last server leaves no connections behind: drop the
            // now-empty entry instead of pinning it for the session lifetime.
            let now_empty = session.connections.is_empty();
            if now_empty {
                pool.sessions.remove(session_id);
            }
            (removed, false)
        }
    };
    // Closing a transport awaits the child's exit: never hold the pool lock.
    for conn in removed {
        conn.close().await;
    }
    if aborted {
        tracing::debug!(
            session = session_id,
            "MCP sync discarded fresh connections: session cleaned up mid-sync"
        );
        for (_, conn) in new_conns {
            conn.close().await;
        }
    }
}

async fn connect_server(name: &str, cfg: &McpServerConfig) -> anyhow::Result<McpConnection> {
    let transport = transport::build_from_config(cfg)?;
    let transport_arc = Arc::from(transport);
    let client = McpClient::new(transport_arc);
    let tools_info = match initialize_tools(&client).await {
        Ok(tools) => tools,
        Err(e) => {
            // Bug #3: a failed handshake must not leak the child. The reader
            // task no longer holds a strong client reference, but close
            // explicitly so the kill + reap happens right here rather than
            // whenever the last clone happens to drop.
            client.close().await;
            return Err(e);
        }
    };
    let tool_count = tools_info.len();
    let tools = build_tools(client.clone(), name, tools_info);
    Ok(McpConnection {
        client: Some(client),
        tools,
        status: ConnStatus::Connected { tool_count },
    })
}

/// Run the initialize handshake and tool discovery for a fresh client.
async fn initialize_tools(client: &McpClient) -> anyhow::Result<Vec<super::protocol::ToolInfo>> {
    client.initialize().await?;
    client.list_tools().await
}

/// Merge per-server tool lists into one `full_name → ToolArc` map.
///
/// Bug #14: server names are sanitized to a shared prefix when tool names
/// are built (`a-b` / `a.b` / `a_b` → `mcp__a_b__…`), so two distinct
/// servers can advertise colliding full names. The first registrant wins;
/// later duplicates are dropped with a `warn!` instead of silently
/// overwriting (which cross-wired tools and bypassed `inject_to` scoping).
/// `kept_by` tracks which server contributed each surviving name so the log
/// names both sides. Input order decides "first" — callers sort by server
/// name to keep that deterministic.
fn merge_tools(per_server: Vec<(String, Vec<ToolArc>)>) -> HashMap<String, ToolArc> {
    let mut out: HashMap<String, ToolArc> = HashMap::new();
    let mut kept_by: HashMap<String, String> = HashMap::new();
    for (server, tools) in per_server {
        for tool in tools {
            let name = tool.name().to_string();
            match kept_by.get(&name) {
                Some(owner) => tracing::warn!(
                    tool = %name,
                    server = server.as_str(),
                    kept_by = owner.as_str(),
                    "MCP tool name collision after server-name normalization; dropping duplicate"
                ),
                None => {
                    // Clone (not move): `server` may still be needed by a
                    // later tool of the same server hitting the warn above.
                    kept_by.insert(name.clone(), server.clone());
                    out.insert(name, tool);
                }
            }
        }
    }
    out
}

/// Return all MCP tool wrappers for `session_id` as a `name → ToolArc` map.
pub fn tools_for(session_id: &str) -> HashMap<String, ToolArc> {
    // Snapshot under the lock, merge outside it.
    let per_server: Vec<(String, Vec<ToolArc>)> = {
        let pool = MCP_POOL.lock().unwrap();
        let Some(session) = pool.sessions.get(session_id) else {
            return HashMap::new();
        };
        let mut servers: Vec<(String, Vec<ToolArc>)> = session
            .connections
            .iter()
            .filter(|(_, c)| matches!(c.status, ConnStatus::Connected { .. }))
            .map(|(name, c)| {
                (
                    name.clone(),
                    c.tools.iter().map(Arc::clone).collect::<Vec<_>>(),
                )
            })
            .collect();
        // HashMap iteration order is process-randomized; sort by server name
        // so "first registrant wins" in `merge_tools` is stable across runs.
        servers.sort_by(|a, b| a.0.cmp(&b.0));
        servers
    };
    merge_tools(per_server)
}

/// Return per-server status for system-prompt injection.
pub fn status_for(session_id: &str) -> Vec<(String, ConnStatus)> {
    let pool = MCP_POOL.lock().unwrap();
    let Some(session) = pool.sessions.get(session_id) else {
        return Vec::new();
    };
    let mut out: Vec<(String, ConnStatus)> = session
        .connections
        .iter()
        .map(|(n, c)| (n.clone(), c.status.clone()))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Remove and tear down all connections for `session_id`.
pub async fn cleanup(session_id: &str) {
    let removed = {
        let mut pool = MCP_POOL.lock().unwrap();
        // A sync that is currently connecting (Phase 2 runs outside the lock)
        // would re-insert its fresh entries in Phase 3; bump the generation
        // so it aborts instead (bug #30). Without an in-flight sync there is
        // nothing to remember — the entry is dropped, keeping the map bounded.
        let has_inflight = pool
            .epochs
            .get(session_id)
            .map(|e| e.inflight > 0)
            .unwrap_or(false);
        if has_inflight {
            if let Some(entry) = pool.epochs.get_mut(session_id) {
                entry.epoch += 1;
            }
        } else {
            pool.epochs.remove(session_id);
        }
        pool.sessions.remove(session_id)
    };
    // Close outside the lock: each close awaits the child's exit.
    if let Some(session) = removed {
        for (_, conn) in session.connections {
            conn.close().await;
        }
    }
}

/// Returns `true` if any MCP tool is currently registered for `session_id`.
/// Convenience for callers that want to short-circuit.
pub fn has_mcp_tools(session_id: &str) -> bool {
    let pool = MCP_POOL.lock().unwrap();
    pool.sessions
        .get(session_id)
        .map(|s| {
            s.connections
                .values()
                .any(|c| matches!(c.status, ConnStatus::Connected { .. }))
        })
        .unwrap_or(false)
}

/// Re-export for callers that need to check the prefix.
pub fn is_mcp_tool_name(name: &str) -> bool {
    is_mcp_tool(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::protocol::ToolInfo;
    use transport::MockTransport;

    /// Build real `ToolArc`s for one fake server (no I/O — `build_tools`
    /// only wraps; the mock client's peer may be dropped unused).
    fn server_tools(server: &str, tool: &str, desc: &str) -> Vec<ToolArc> {
        let (client, _peer) = MockTransport::pair();
        build_tools(
            McpClient::new(Arc::new(client)),
            server,
            vec![ToolInfo {
                name: tool.into(),
                description: Some(desc.into()),
                input_schema: serde_json::json!({"type": "object"}),
            }],
        )
    }

    /// Bug #14: `a-b` and `a_b` normalize to the same `mcp__a_b__` prefix,
    /// so their same-named tools collide. `merge_tools` must keep exactly
    /// one — the first registrant in input order — instead of silently
    /// overwriting, and must not panic.
    // `McpClient::new` spawns a reader task, so a reactor must exist.
    #[tokio::test]
    async fn merge_tools_drops_duplicate_after_normalization() {
        let merged = merge_tools(vec![
            ("a-b".to_string(), server_tools("a-b", "echo", "from a-b")),
            ("a_b".to_string(), server_tools("a_b", "echo", "from a_b")),
        ]);
        assert_eq!(
            merged.len(),
            1,
            "exactly one survivor, got {:?}",
            merged.keys().collect::<Vec<_>>()
        );
        let tool = merged.get("mcp__a_b__echo").expect("normalized full name");
        assert_eq!(tool.description(), "from a-b", "first registrant wins");
    }

    /// Same inputs, reversed order: the other server's tool survives —
    /// proving first-wins follows input order (callers sort by server name),
    /// not tool identity.
    // `McpClient::new` spawns a reader task, so a reactor must exist.
    #[tokio::test]
    async fn merge_tools_first_registrant_follows_input_order() {
        let merged = merge_tools(vec![
            ("a_b".to_string(), server_tools("a_b", "echo", "from a_b")),
            ("a-b".to_string(), server_tools("a-b", "echo", "from a-b")),
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!(
            merged["mcp__a_b__echo"].description(),
            "from a_b",
            "first registrant wins"
        );
    }

    /// Disjoint tool names across servers all survive — the guard only
    /// drops true full-name duplicates.
    // `McpClient::new` spawns a reader task, so a reactor must exist.
    #[tokio::test]
    async fn merge_tools_keeps_disjoint_names() {
        let merged = merge_tools(vec![
            ("a-b".to_string(), server_tools("a-b", "echo", "from a-b")),
            ("c".to_string(), server_tools("c", "echo", "from c")),
        ]);
        assert_eq!(merged.len(), 2);
        assert!(merged.contains_key("mcp__a_b__echo"));
        assert!(merged.contains_key("mcp__c__echo"));
    }

    #[test]
    fn tools_for_empty_session_returns_empty() {
        let tools = tools_for("nonexistent-session");
        assert!(tools.is_empty());
    }

    #[test]
    fn status_for_empty_session_returns_empty() {
        let status = status_for("nonexistent-session");
        assert!(status.is_empty());
    }

    #[tokio::test]
    async fn cleanup_removes_session() {
        // Insert a dummy empty session entry.
        {
            let mut pool = MCP_POOL.lock().unwrap();
            pool.sessions.entry("cleanup-test".to_string()).or_default();
        }
        assert!(
            MCP_POOL
                .lock()
                .unwrap()
                .sessions
                .contains_key("cleanup-test")
        );
        cleanup("cleanup-test").await;
        assert!(
            !MCP_POOL
                .lock()
                .unwrap()
                .sessions
                .contains_key("cleanup-test")
        );
    }

    #[tokio::test]
    async fn sync_with_empty_desired_is_noop() {
        // Ensure no panic and empty result.
        sync("noop-session", &[]).await;
        assert!(tools_for("noop-session").is_empty());
        // A session without enabled servers must not materialise an entry in
        // the process-global pool (it would otherwise pin it forever).
        assert!(
            !MCP_POOL
                .lock()
                .unwrap()
                .sessions
                .contains_key("noop-session")
        );
        cleanup("noop-session").await;
    }

    #[tokio::test]
    async fn sync_with_bad_command_records_failed_status() {
        let desired = vec![(
            "bad-server".to_string(),
            McpServerConfig {
                enabled: true,
                command: Some("/nonexistent/binary/that/does/not/exist".into()),
                ..Default::default()
            },
        )];
        sync("bad-session", &desired).await;
        let status = status_for("bad-session");
        assert_eq!(status.len(), 1);
        assert!(matches!(status[0].1, ConnStatus::Failed(_)));
        // No tools available.
        assert!(tools_for("bad-session").is_empty());
        cleanup("bad-session").await;
    }
}

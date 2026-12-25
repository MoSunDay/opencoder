//! MCP JSON-RPC client.
//!
//! Owns a transport, dispatches incoming responses to waiting callers via
//! `oneshot` channels keyed by JSON-RPC id, and provides high-level helpers
//! for the three MCP methods we need: `initialize`, `tools/list`, `tools/call`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use serde_json::Value;
use tokio::sync::{oneshot, watch};

use super::protocol::{
    ClientInfo, InitializeParams, InitializeResult, JsonRpcBase, JsonRpcRequest, JsonRpcResponse,
    ToolCallResult, ToolsListResult, PROTOCOL_VERSION,
};
use super::transport::McpTransport;

/// Timeout for the `initialize` handshake (server may be slow on first launch).
const INIT_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout for `tools/list`.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// Timeout for individual `tools/call` invocations.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

pub struct McpClient {
    transport: Arc<dyn McpTransport>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<JsonRpcResponse>>>,
    /// Shutdown signal for the background reader. `Drop` fires it, so the
    /// reader can never outlive the client: it releases its transport handle
    /// and closes the transport (killing + reaping the child process).
    shutdown: watch::Sender<bool>,
}

impl McpClient {
    /// Create a new client and spawn the background reader task that routes
    /// incoming JSON-RPC responses to waiting callers.
    ///
    /// The reader holds a [`Weak`] handle, not a strong `Arc`: it must not
    /// extend the client's lifetime. Dropping the client — or calling
    /// [`close`](Self::close) — wakes it through the shutdown watch channel;
    /// it then closes the transport, which is what actually kills the child.
    pub fn new(transport: Arc<dyn McpTransport>) -> Arc<Self> {
        let (shutdown, shutdown_rx) = watch::channel(false);
        let client = Arc::new(Self {
            transport,
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            shutdown,
        });
        client.spawn_reader(shutdown_rx);
        client
    }

    fn spawn_reader(self: &Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        // Weak: the reader must never be the thing keeping the client (and
        // therefore the child process) alive.
        let client = Arc::downgrade(self);
        // The transport clone is released when this task exits. Combined with
        // the explicit `close` below, that guarantees the child is torn down
        // even though the task itself owns no client reference.
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            loop {
                let line = tokio::select! {
                    // `Drop` / `close()` fired, or every sender is gone.
                    _ = shutdown.changed() => break,
                    line = transport.recv() => match line {
                        Ok(line) => line,
                        Err(_) => break, // transport closed
                    },
                };
                let Some(client) = client.upgrade() else {
                    break;
                };
                let Ok(resp) = serde_json::from_str::<JsonRpcResponse>(&line) else {
                    continue;
                };
                let Some(id) = resp.id else {
                    continue; // notification, ignore
                };
                // Bind first so the pending-map guard drops before `client`
                // (an upgraded temporary) does at the end of the iteration.
                let tx = client
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                if let Some(tx) = tx {
                    let _ = tx.send(resp);
                }
            }
            // Fail all pending requests on transport close.
            if let Some(client) = client.upgrade() {
                client
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
            }
            // Kill and reap the child process (no-op for in-memory transports).
            transport.close().await;
        });
    }

    /// Send a JSON-RPC *request* and await the `result` field of its response.
    async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        struct PendingGuard<'a> {
            pending: &'a Mutex<HashMap<u64, oneshot::Sender<JsonRpcResponse>>>,
            id: u64,
        }
        impl Drop for PendingGuard<'_> {
            fn drop(&mut self) {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&self.id);
            }
        }

        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        let _guard = PendingGuard {
            pending: &self.pending,
            id,
        };

        let req = JsonRpcRequest {
            base: JsonRpcBase {
                jsonrpc: "2.0".into(),
                id: Some(id),
            },
            method: method.to_string(),
            params: Some(params),
        };
        let msg = serde_json::to_string(&req)?;
        self.transport.send(&msg).await?;

        let resp = tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| anyhow!("MCP `{method}` timed out after {:?}", timeout))??;

        if let Some(err) = resp.error {
            return Err(anyhow!(err.to_string()));
        }
        resp.result
            .ok_or_else(|| anyhow!("MCP `{method}` returned no result"))
    }

    /// Send a JSON-RPC *notification* (no id, no response expected).
    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let req = JsonRpcRequest {
            base: JsonRpcBase {
                jsonrpc: "2.0".into(),
                id: None,
            },
            method: method.to_string(),
            params: if params.is_null() { None } else { Some(params) },
        };
        let msg = serde_json::to_string(&req)?;
        self.transport.send(&msg).await?;
        Ok(())
    }

    // ---- High-level MCP methods ----

    /// Perform the MCP initialize handshake.
    pub async fn initialize(&self) -> Result<InitializeResult> {
        let params = serde_json::to_value(InitializeParams {
            protocol_version: PROTOCOL_VERSION.to_string(),
            capabilities: serde_json::json!({}),
            client_info: ClientInfo {
                name: "opencoder".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
        })?;
        let result_val = self.request("initialize", params, INIT_TIMEOUT).await?;
        let init_result: InitializeResult = serde_json::from_value(result_val)?;

        // Per spec, the client must send this notification after initialize.
        self.notify("notifications/initialized", Value::Null)
            .await?;

        Ok(init_result)
    }

    /// List available tools from the server.
    pub async fn list_tools(&self) -> Result<Vec<super::protocol::ToolInfo>> {
        let result_val = self
            .request("tools/list", serde_json::json!({}), LIST_TIMEOUT)
            .await?;
        let list: ToolsListResult = serde_json::from_value(result_val)?;
        Ok(list.tools)
    }

    /// Call a tool by name with the given arguments.
    pub async fn call_tool(&self, name: &str, arguments: &Value) -> Result<ToolCallResult> {
        let params = serde_json::json!({
            "name": name,
            "arguments": arguments,
        });
        let result_val = self.request("tools/call", params, CALL_TIMEOUT).await?;
        let call_result: ToolCallResult = serde_json::from_value(result_val)?;
        Ok(call_result)
    }

    /// Close the underlying transport and stop the background reader.
    ///
    /// Idempotent and safe to call while tool wrappers still hold an `Arc` to
    /// this client: the transport is closed for every clone. `Drop` fires the
    /// same shutdown signal, so plain drops (pool removal, session cleanup,
    /// cancelled handshake) tear the child down as well.
    pub async fn close(&self) {
        let _ = self.shutdown.send(true);
        self.transport.close().await;
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        // Wake the reader task; it owns the last transport handle and closes
        // it (kill + reap). If the runtime never polls it again, dropping the
        // task still drops that handle, and the child was spawned with
        // `kill_on_drop` — so the process cannot outlive the client.
        let _ = self.shutdown.send(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::transport::{McpTransport, MockTransport};

    fn mock_client() -> (Arc<McpClient>, MockTransport) {
        let (a, b) = MockTransport::pair();
        (McpClient::new(Arc::new(a)), b)
    }

    /// Helper: spawn a background task that reads one JSON-RPC request from the
    /// server side and replies with `result`.
    fn auto_responder(
        peer: MockTransport,
        result: Value,
    ) -> tokio::task::JoinHandle<(u64, String)> {
        tokio::spawn(async move {
            let line = peer.recv().await.unwrap();
            let req: JsonRpcRequest = serde_json::from_str(&line).unwrap();
            let id = req.base.id.unwrap();
            let resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            });
            peer.send_raw(resp.to_string());
            (id, req.method)
        })
    }

    #[tokio::test]
    async fn initialize_handshake() {
        let (client, server_side) = mock_client();
        let responder = auto_responder(
            server_side.clone(),
            serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "serverInfo": {"name": "test", "version": "1.0"}
            }),
        );

        let result = client.initialize().await.unwrap();
        let (_, method) = responder.await.unwrap();
        assert_eq!(method, "initialize");
        assert_eq!(result.protocol_version, "2024-11-05");

        // The notification follows; consume it.
        let notif_line = server_side.recv().await.unwrap();
        let notif: JsonRpcRequest = serde_json::from_str(&notif_line).unwrap();
        assert_eq!(notif.method, "notifications/initialized");
        assert!(notif.base.id.is_none());
    }

    #[tokio::test]
    async fn list_tools_returns_advertised_tools() {
        let (client, server_side) = mock_client();
        let responder = auto_responder(
            server_side,
            serde_json::json!({
                "tools": [
                    {"name": "greet", "description": "say hi",
                     "inputSchema": {"type": "object"}},
                    {"name": "echo", "description": "echo text",
                     "inputSchema": {"type": "object"}}
                ]
            }),
        );

        let tools = client.list_tools().await.unwrap();
        let (_, method) = responder.await.unwrap();
        assert_eq!(method, "tools/list");
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "greet");
        assert_eq!(tools[1].name, "echo");
    }

    #[tokio::test]
    async fn call_tool_returns_content() {
        let (client, server_side) = mock_client();
        let responder = auto_responder(
            server_side,
            serde_json::json!({
                "content": [{"type": "text", "text": "hello from tool"}],
                "isError": false
            }),
        );

        let result = client
            .call_tool("greet", &serde_json::json!({"name": "world"}))
            .await
            .unwrap();
        let (_, method) = responder.await.unwrap();
        assert_eq!(method, "tools/call");
        assert!(!result.is_error);
        assert_eq!(result.text(), "hello from tool");
    }

    #[tokio::test]
    async fn call_tool_propagates_error_response() {
        let (client, server_side) = mock_client();
        let peer = server_side.clone();
        tokio::spawn(async move {
            let line = peer.recv().await.unwrap();
            let req: JsonRpcRequest = serde_json::from_str(&line).unwrap();
            let id = req.base.id.unwrap();
            peer.send_raw(
                serde_json::json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": {"code": -32601, "message": "tool not found"}
                })
                .to_string(),
            );
        });

        let result = client.call_tool("missing", &Value::Null).await;
        assert!(result.is_err());
        let msg = format!("{:#}", result.unwrap_err());
        assert!(msg.contains("tool not found"));
    }

    #[tokio::test]
    async fn request_cleans_up_pending_entry_on_send_error_and_cancellation() {
        struct FailingSend;
        #[async_trait::async_trait]
        impl McpTransport for FailingSend {
            async fn send(&self, _msg: &str) -> Result<()> {
                Err(anyhow!("broken pipe"))
            }
            async fn recv(&self) -> Result<String> {
                futures::future::pending().await
            }
            async fn close(&self) {}
        }

        let failing = McpClient::new(Arc::new(FailingSend));
        let err = failing
            .request("tools/list", Value::Null, Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("broken pipe"), "{err}");
        assert!(
            failing.pending.lock().unwrap().is_empty(),
            "send failure must remove pending entry"
        );

        // Cancellation (dropped future while waiting for reply) must also clean up.
        let (client_t, _server_t) = MockTransport::pair();
        let client = McpClient::new(Arc::new(client_t));
        {
            let fut = client.request("tools/list", Value::Null, Duration::from_secs(10));
            tokio::pin!(fut);
            let _ = tokio::time::timeout(Duration::from_millis(20), &mut fut).await;
        }
        assert!(
            client.pending.lock().unwrap().is_empty(),
            "dropped request future must remove pending entry"
        );
        client.close().await;
    }
}

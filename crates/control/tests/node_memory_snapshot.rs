//! Register + heartbeat round trip over the real WS transport: the hub accepts
//! snapshots with or without memory readings, keeps the reported values, and
//! the resulting views drive the memory-aware placement rules.
use opencoder_core::fleet::*;
use opencoder_core::message::now_ms;
use opencoder_node::fleet::NodeService;
use serde_json::json;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

/// Node double whose every snapshot reports `memory` as `(capacity, available)`.
struct MemoryNode {
    id: &'static str,
    memory: Option<(u64, u64)>,
    sequence: AtomicU64,
    revision: tokio::sync::watch::Sender<u64>,
}

fn node(id: &'static str, memory: Option<(u64, u64)>) -> Arc<MemoryNode> {
    Arc::new(MemoryNode {
        id,
        memory,
        sequence: AtomicU64::new(0),
        revision: tokio::sync::watch::channel(0).0,
    })
}

#[async_trait::async_trait]
impl NodeService for MemoryNode {
    fn registration(&self) -> NodeRegistration {
        NodeRegistration {
            id: self.id.into(),
            name: self.id.into(),
            version: "test".into(),
            maintenance_agent_id: format!("maintainer-{}", self.id),
            protocol_version: PROTOCOL_VERSION,
            kinds: vec![ExecutionKind::Agent],
        }
    }
    fn snapshot(&self) -> NodeSnapshot {
        NodeSnapshot {
            generation: format!("host-00000000000000000001-{}", self.id),
            sequence: self.sequence.fetch_add(1, Ordering::SeqCst) + 1,
            cpu_capacity: 4.0,
            memory_capacity_bytes: self.memory.map(|(capacity, _)| capacity),
            memory_available_bytes: self.memory.map(|(_, available)| available),
            active_agent_loops: 0,
            active_runs: 0,
            pending_runs: 0,
            max_runs: 4,
            queue_order: QueueOrder::Fifo,
            ready: true,
            resource_error: None,
            operators: Vec::new(),
        }
    }
    fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.revision.subscribe()
    }
    async fn indexes(&self) -> anyhow::Result<Vec<ExecutionIndex>> {
        Ok(Vec::new())
    }
    async fn handle(&self, _operation: NodeOperation) -> RpcReply {
        RpcReply::ok(json!({}))
    }
}

struct Server {
    state: Arc<opencoder_control::AppState>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        self.state.lifecycle.retire();
    }
}

async fn start(root: &Path, node: Arc<MemoryNode>) -> Server {
    let state = opencoder_control::new_state(root.join("work"), root.join("control"), None)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = opencoder_control::build_app(state.clone(), Some("memory-test".into()), false);
    let http = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let remote = url.clone();
    let channel = tokio::spawn(async move {
        let _ = opencoder_node::fleet::run(&remote, "memory-test", node).await;
    });
    Server {
        state,
        tasks: vec![http, channel],
    }
}

/// Resolves once the predicate holds; `false` after the timeout.
async fn until(mut predicate: impl AsyncFnMut() -> bool) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !predicate().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok()
}

/// Boots a server, links the node and waits for its first complete report.
async fn link(root: &Path, node: Arc<MemoryNode>) -> Server {
    let server = start(root, node.clone()).await;
    let state = server.state.clone();
    let id = node.id;
    assert!(
        until(|| async {
            state.hub.views().await.iter().any(|n| {
                n.registration.id == id && n.online && n.snapshot.as_ref().is_some_and(|s| s.ready)
            })
        })
        .await,
        "node never completed its first report"
    );
    server
}

async fn reported(server: &Server) -> NodeView {
    server
        .state
        .hub
        .views()
        .await
        .into_iter()
        .next()
        .expect("one attached node")
}

#[tokio::test]
async fn heartbeat_memory_fields_reach_the_hub_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let _scope = opencoder_core::config::scoped_config_home(root.path().join("home"));
    let server = link(root.path(), node("node-memory", Some((8 << 30, 3 << 30)))).await;
    let view = reported(&server).await;
    let snapshot = view.snapshot.as_ref().unwrap();
    assert_eq!(snapshot.memory_capacity_bytes, Some(8 << 30));
    assert_eq!(snapshot.memory_available_bytes, Some(3 << 30));
    assert!(snapshot.sequence >= 1);
    // The published view feeds the placement rules: an estimate above the
    // reported availability excludes the node, one within it still fits.
    let views = server.state.hub.views().await;
    assert!(select_node(&views, ExecutionKind::Agent, None, now_ms(), Some(4 << 30)).is_none());
    assert!(select_node(&views, ExecutionKind::Agent, None, now_ms(), Some(3 << 30)).is_some());
}

#[tokio::test]
async fn snapshots_without_memory_readings_are_still_accepted() {
    let root = tempfile::tempdir().unwrap();
    let _scope = opencoder_core::config::scoped_config_home(root.path().join("home"));
    let server = link(root.path(), node("node-no-memory", None)).await;
    let view = reported(&server).await;
    assert!(view.online);
    let snapshot = view.snapshot.as_ref().unwrap();
    // Older nodes and failed probes stay `None`: unknown, never zero.
    assert_eq!(snapshot.memory_capacity_bytes, None);
    assert_eq!(snapshot.memory_available_bytes, None);
    // Unknown memory does not constrain placement.
    let views = server.state.hub.views().await;
    assert!(select_node(&views, ExecutionKind::Agent, None, now_ms(), Some(1 << 40)).is_some());
}

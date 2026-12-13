//! An image-only first turn (empty prompt + attachments) must be admitted by
//! the node workload and reach the model as a `ContentBlock::Image`. The web
//! API accepts empty text + images; the workload used to skip the initial
//! POST whenever the prompt was blank, leaving the new session idle with the
//! attachments dropped.
#![cfg(not(windows))]
mod support;

use opencoder_core::fleet::*;
use opencoder_core::{ContentBlock, Role};
use opencoder_node::fleet::NodeService;
use opencoder_store::{Store, TursoStore};
use serde_json::json;
use support::{assignment, mock, settled, worker};

/// A valid 1x1 transparent PNG (magic-number check on the node API).
const PIXEL_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

#[tokio::test]
async fn image_only_initial_input_is_admitted_and_reaches_the_model() {
    let _host_config = support::isolated_config();
    let dir = tempfile::tempdir().unwrap();
    let client = mock();
    let node = worker(dir.path(), client.clone()).await;
    let id = "agent-image-only";
    let accepted = node
        .handle(NodeOperation::Create {
            assignment: assignment(
                &node,
                id,
                ExecutionKind::Agent,
                json!({"prompt":"","images":[PIXEL_PNG]}),
                None,
            ),
        })
        .await;
    assert_eq!(accepted.status, 200, "{accepted:?}");
    let detail = settled(&node, id).await;
    assert_eq!(detail["execution"]["status"], "idle", "{detail}");
    for (i, request) in client.requests().iter().enumerate() {
        eprintln!(
            "request {i} roles={:?}",
            request
                .messages
                .iter()
                .map(|m| (m.role, m.blocks.len()))
                .collect::<Vec<_>>()
        );
    }
    assert!(client.call_count() >= 1, "the image-only turn must execute");
    assert!(
        client.requests()[0]
            .messages
            .iter()
            .any(|message| message.role == Role::User
                && message.blocks.iter().any(|block| matches!(
                    block,
                    ContentBlock::Image { url, .. } if url == PIXEL_PNG
                ))),
        "model must receive the image block"
    );
    node.shutdown().await.unwrap();
    drop(node);

    let store = TursoStore::open(dir.path().join("node/runtime.db"))
        .await
        .unwrap();
    let messages = store.load_messages(id).await.unwrap();
    let users: Vec<_> = messages
        .iter()
        .filter(|message| message.role == Role::User)
        .collect();
    assert_eq!(users.len(), 1, "one durable user turn: {messages:?}");
    assert!(
        users[0].blocks.iter().any(|block| matches!(
            block,
            ContentBlock::Image { url, .. } if url == PIXEL_PNG
        )),
        "the user message must persist the image block: {messages:?}"
    );
}

//! Session image payloads: base64 attachments in the create body and in the
//! relay fallback must survive the control-plane body limits and the
//! server→node command frame (the real node client, not a mock socket).

use crate::support::Harness;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use opencoder_core::fleet::{ExecutionKind, ExecutionStatus};
use reqwest::Method;
use serde_json::{json, Value};

/// A PNG-signature data URI whose decoded payload is `decoded_bytes` long.
fn image_data_uri(decoded_bytes: usize) -> String {
    let mut raw = b"\x89PNG\r\n\x1a\n".to_vec();
    raw.resize(8 + decoded_bytes, 7);
    format!("data:image/png;base64,{}", STANDARD.encode(raw))
}

/// Failure diagnostics without dumping a multi-megabyte body.
fn failure(body: &Value) -> String {
    body["error"]
        .as_str()
        .unwrap_or("unexpected status")
        .to_string()
}

#[tokio::test]
async fn session_create_carries_multimegabyte_images_to_the_node_journal() {
    let h = Harness::new().await;
    // ~4 MiB base64: above the old 2 MiB route limit, well under the 36 MiB
    // session body limit shared with the web API.
    let image = image_data_uri(3 * 1024 * 1024);
    let (status, body) = h
        .req(
            Method::POST,
            "/api/sessions",
            Some(json!({
                "id": "operator-image-create-1",
                "agent": "act",
                "prompt": "look",
                "images": [image],
            })),
        )
        .await;
    assert_eq!(status, 200, "{}", failure(&body));
    assert_eq!(body["id"], json!("operator-image-create-1"));
    let request = h
        .node
        .journal_request("operator-image-create-1")
        .expect("journalled create request");
    assert_eq!(request["input"]["images"][0], json!(image));
}

#[tokio::test]
async fn session_relay_forwards_multimegabyte_images_as_http_commands() {
    let h = Harness::new().await;
    h.put_index(
        "operator-image-relay-1",
        ExecutionKind::Operator,
        ExecutionStatus::Idle,
    )
    .await;
    h.node.set_command(
        "operator-image-relay-1",
        "http",
        200,
        json!({"answer": "from-node"}),
    );
    let image = image_data_uri(3 * 1024 * 1024);
    let (status, body) = h
        .req(
            Method::POST,
            "/api/sessions/operator-image-relay-1/prompt",
            Some(json!({"prompt": "look", "images": [image]})),
        )
        .await;
    assert_eq!(status, 200, "{}", failure(&body));
    assert_eq!(body["answer"], json!("from-node"));
    let (_, action, input) = h
        .node
        .seen_commands()
        .into_iter()
        .find(|(id, _, _)| id == "operator-image-relay-1")
        .expect("relay command reached the node");
    assert_eq!(action, "http");
    assert_eq!(input["method"], json!("POST"));
    assert_eq!(input["tail"], json!("prompt"));
    assert_eq!(input["body"]["images"][0], json!(image));
}

#[tokio::test]
async fn session_create_command_frame_exceeds_the_node_client_default() {
    let h = Harness::new().await;
    // 5 × 3.5 MiB valid PNGs (~23.3 MiB base64): every single image respects
    // the 4 MiB per-image limit while the combined frame exceeds the node
    // websocket client's 16 MiB default cap and stays under `MAX_COMMAND_BYTES`.
    let image = image_data_uri(3500 * 1024);
    let images = vec![image.clone(); 5];
    let (status, body) = h
        .req(
            Method::POST,
            "/api/sessions",
            Some(json!({
                "id": "operator-image-create-2",
                "agent": "act",
                "prompt": "look",
                "images": images,
            })),
        )
        .await;
    assert_eq!(status, 200, "{}", failure(&body));
    let request = h
        .node
        .journal_request("operator-image-create-2")
        .expect("journalled create request");
    assert_eq!(request["input"]["images"].as_array().map(Vec::len), Some(5));
    assert_eq!(request["input"]["images"][0], json!(image));
}

#[tokio::test]
async fn session_create_rejects_invalid_and_oversized_images_before_dispatch() {
    let h = Harness::new().await;
    let oversized = image_data_uri(4 * 1024 * 1024 + 1);
    let valid = image_data_uri(64);
    let too_many = vec![valid; 7];
    for (id, images, needle) in [
        (
            "operator-bad-size",
            json!([oversized]),
            "exceeds the maximum",
        ),
        ("operator-bad-count", json!(too_many), "too many images"),
        (
            "operator-bad-scheme",
            json!(["file:///etc/passwd"]),
            "local paths",
        ),
        ("operator-bad-shape", json!("not-an-array"), "array"),
    ] {
        let (status, body) = h
            .req(
                Method::POST,
                "/api/sessions",
                Some(json!({
                    "id": id,
                    "agent": "act",
                    "prompt": "look",
                    "images": images,
                })),
            )
            .await;
        assert_eq!(status, 400, "{id}: {body}");
        assert!(
            body["error"].as_str().unwrap_or_default().contains(needle),
            "{id}: {body}"
        );
        assert!(
            h.node.journal_request(id).is_none(),
            "{id} must not reach the node journal"
        );
    }
}

#[tokio::test]
async fn session_relay_returns_multimegabyte_node_replies() {
    let h = Harness::new().await;
    h.put_index(
        "operator-image-reply-1",
        ExecutionKind::Operator,
        ExecutionStatus::Idle,
    )
    .await;
    // A transcript reply carrying image data URIs must survive the node →
    // control reply frame (the old 2 MiB cap failed the whole refresh).
    let blob = "a".repeat(3 * 1024 * 1024);
    h.node
        .set_command("operator-image-reply-1", "http", 200, json!({"blob": blob}));
    let (status, body) = h
        .req(
            Method::GET,
            "/api/sessions/operator-image-reply-1/messages",
            None,
        )
        .await;
    assert_eq!(status, 200, "{}", failure(&body));
    assert_eq!(body["blob"].as_str().map(str::len), Some(3 * 1024 * 1024));
}

#[tokio::test]
async fn session_relay_rejects_invalid_images_before_forwarding_to_node() {
    let h = Harness::new().await;
    h.put_index(
        "operator-image-relay-bad",
        ExecutionKind::Operator,
        ExecutionStatus::Idle,
    )
    .await;
    let oversized = image_data_uri(4 * 1024 * 1024 + 1);
    for tail in ["prompt", "steer"] {
        for (images, needle) in [
            (json!([oversized.clone()]), "exceeds the maximum"),
            (json!(["file:///etc/passwd"]), "local paths"),
            (json!("not-an-array"), "array"),
        ] {
            let (status, body) = h
                .req(
                    Method::POST,
                    &format!("/api/sessions/operator-image-relay-bad/{tail}"),
                    Some(json!({"prompt": "look", "images": images})),
                )
                .await;
            assert_eq!(status, 400, "{tail}: {body}");
            assert!(
                body["error"].as_str().unwrap_or_default().contains(needle),
                "{tail}: {body}"
            );
        }
    }
    assert!(
        h.node.seen_commands().is_empty(),
        "invalid relayed images must be rejected at control plane without calling node"
    );
}

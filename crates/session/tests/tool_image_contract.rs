//! Contract test: a tool that returns images (e.g. `view_image`) must cause
//! the subsequent LLM request to rehome those images as `image_url` parts on a
//! `role:"user"` message (the `tool` role carries a plain string per the OpenAI
//! spec). This is the acceptance contract for multimodal TUI support under the
//! qwen vision-model namespace — deterministic, zero-network.

use std::sync::Arc;

use opencoder_core::{resolve_agent, Config};
use opencoder_llm::{ChatStream, CompletedToolCall, LlmEvent, MockChatClient, Usage};
use opencoder_session::{run, SessionState};

/// 1×1 transparent PNG (70 bytes). Written to the working dir so the
/// `view_image` tool can read it.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc, 0xff, 0x9f, 0xa1,
    0x1e, 0x00, 0x07, 0x82, 0x02, 0x7f, 0x3d, 0xc8, 0x48, 0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn done(text: &str) -> LlmEvent {
    LlmEvent::Completed {
        text: text.to_string(),
        tool_calls: Vec::<CompletedToolCall>::new(),
        usage: Some(Usage {
            input_tokens: 1,
            output_tokens: 1,
            total_tokens: 2,
            ..Default::default()
        }),
    }
}

/// An LLM turn that asks the model to call `view_image` on a relative path.
fn view_image_turn() -> LlmEvent {
    LlmEvent::Completed {
        text: "Let me look at that image.".into(),
        tool_calls: vec![CompletedToolCall {
            id: "vi-1".into(),
            name: "view_image".into(),
            input: serde_json::json!({"path": "tiny.png"}),
        }],
        usage: None,
    }
}

/// Build a session configured for a vision-capable model under the qwen
/// provider namespace, mirroring a production qwen3-vl deployment.
async fn qwen_session(client: Arc<dyn ChatStream>) -> (tempfile::TempDir, SessionState) {
    let dir = tempfile::tempdir().unwrap();
    // Write the test image to the working dir so view_image can read it.
    std::fs::write(dir.path().join("tiny.png"), TINY_PNG).unwrap();
    let agent = resolve_agent("act").unwrap();
    let config = Config {
        model: "qwen3.8/qwen3-vl-plus".into(),
        multimodal: Some(true),
        ..Config::default()
    };
    let s = SessionState::new(
        "contract-session",
        agent,
        config,
        client,
        dir.path().to_path_buf(),
    );
    (dir, s)
}

#[tokio::test]
async fn tool_returned_image_reaches_request_body() {
    // Script: turn 1 → view_image tool call; turn 2 → final text.
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![
                LlmEvent::TextDelta("looking".into()),
                view_image_turn(),
            ])
            .push_script(vec![
                LlmEvent::TextDelta("it is a 1x1 image".into()),
                done("it is a 1x1 image"),
            ]),
    );
    let client: Arc<dyn ChatStream> = mock.clone();
    let (_dir, mut s) = qwen_session(client).await;

    run(&mut s, "analyze tiny.png".into(), |_| {})
        .await
        .unwrap();

    let reqs = mock.requests();
    assert!(
        reqs.len() >= 2,
        "expected at least 2 requests (tool call + result), got {}",
        reqs.len()
    );
    assert!(
        reqs[0]
            .tools
            .iter()
            .any(|t| t["function"]["name"] == "view_image"),
        "act primary agent must advertise view_image in request tools: {:?}",
        reqs[0].tools
    );

    // The second request must carry the tool result as a STRING-content `tool`
    // message (OpenAI spec) ...
    let second = &reqs[1];
    let wire_messages_101 = opencoder_llm::lower_messages(&second.messages);
    let tool_msg = wire_messages_101
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap_or_else(|| {
            panic!(
                "expected a 'tool' message in second request: {:?}",
                opencoder_llm::lower_messages(&second.messages)
            )
        });
    assert!(
        tool_msg["content"].is_string(),
        "tool content must be a plain string (OpenAI spec), got: {tool_msg:?}"
    );

    // ... and the tool-returned image is rehomed onto a `role:"user"` message as
    // a legal `image_url` part (images cannot live on the `tool` role).
    let wire_messages_117 = opencoder_llm::lower_messages(&second.messages);
    let user_with_image = wire_messages_117
        .iter()
        .filter(|m| m["role"] == "user")
        .find(|m| {
            m["content"]
                .as_array()
                .map(|parts| parts.iter().any(|p| p["type"] == "image_url"))
                .unwrap_or(false)
        })
        .unwrap_or_else(|| {
            panic!(
                "expected a 'user' message with an image_url part: {:?}",
                opencoder_llm::lower_messages(&second.messages)
            )
        });

    let content = user_with_image["content"]
        .as_array()
        .expect("user image content must be an array");
    assert!(
        content.iter().any(|p| p["type"] == "image_url"
            && p["image_url"]["url"]
                .as_str()
                .map(|u| u.starts_with("data:image/"))
                .unwrap_or(false)),
        "user message must contain an image_url part with a data URI: {content:?}"
    );
    assert!(
        content.iter().any(|p| p["type"] == "text"),
        "user message must also carry a text part: {content:?}"
    );
}

#[tokio::test]
async fn plan_agent_advertises_and_executes_view_image() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("tiny.png"), TINY_PNG).unwrap();
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![view_image_turn()])
            .push_script(vec![done("inspected in plan mode")]),
    );
    let client: Arc<dyn ChatStream> = mock.clone();
    let agent = resolve_agent("plan").unwrap();
    let mut s = SessionState::new(
        "contract-plan-vi",
        agent,
        Config {
            model: "qwen3.8/qwen3-vl-plus".into(),
            multimodal: Some(true),
            ..Config::default()
        },
        client,
        dir.path().to_path_buf(),
    );

    run(&mut s, "inspect tiny.png".into(), |_| {})
        .await
        .unwrap();

    let reqs = mock.requests();
    assert!(reqs.len() >= 2, "expected 2 rounds, got {}", reqs.len());
    assert!(
        reqs[0]
            .tools
            .iter()
            .any(|t| t["function"]["name"] == "view_image"),
        "plan primary agent must advertise view_image"
    );
    let wire = opencoder_llm::lower_messages(&reqs[1].messages);
    let tool_msg = wire
        .iter()
        .find(|m| m["role"] == "tool")
        .expect("tool result present");
    let body = tool_msg["content"].as_str().expect("string tool content");
    assert!(
        !body.starts_with("[error]"),
        "plan mode must admit view_image without error, got: {body}"
    );
    assert!(
        wire.iter().any(|m| {
            m["role"] == "user"
                && m["content"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|p| p["type"] == "image_url"))
        }),
        "plan mode view_image result must forward image_url to the model"
    );
}

#[tokio::test]
async fn view_image_svg_rejection_does_not_poison_next_request() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("pelican.svg"),
        br#"<svg xmlns="http://www.w3.org/2000/svg"></svg>"#,
    )
    .unwrap();
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![LlmEvent::Completed {
                text: String::new(),
                tool_calls: vec![CompletedToolCall {
                    id: "vi-svg".into(),
                    name: "view_image".into(),
                    input: serde_json::json!({"path": "pelican.svg"}),
                }],
                usage: None,
            }])
            .push_script(vec![done("will rasterize to png first")]),
    );
    let client: Arc<dyn ChatStream> = mock.clone();
    let mut s = SessionState::new(
        "contract-svg-reject",
        resolve_agent("act").unwrap(),
        Config {
            model: "qwen3.8/qwen3-vl-plus".into(),
            multimodal: Some(true),
            ..Config::default()
        },
        client,
        dir.path().to_path_buf(),
    );

    run(&mut s, "view pelican.svg".into(), |_| {})
        .await
        .unwrap();

    let reqs = mock.requests();
    assert!(reqs.len() >= 2);
    let wire = opencoder_llm::lower_messages(&reqs[1].messages);
    let tool_msg = wire
        .iter()
        .find(|m| m["role"] == "tool")
        .expect("tool result present");
    let body = tool_msg["content"].as_str().unwrap();
    assert!(
        body.starts_with("[error]") && body.contains("SVG"),
        "svg call must return an error guiding rasterization, got: {body}"
    );
    let has_image_url = wire.iter().any(|m| {
        m["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|p| p["type"] == "image_url"))
    });
    assert!(
        !has_image_url,
        "rejected svg must never inject an image_url part into the next request"
    );
}

#[tokio::test]
async fn multimodal_disabled_hides_view_image_and_denies_hallucinated_call() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("tiny.png"), TINY_PNG).unwrap();
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![view_image_turn()])
            .push_script(vec![done("multimodal disabled")]),
    );
    let client: Arc<dyn ChatStream> = mock.clone();
    let mut s = SessionState::new(
        "contract-multimodal-off",
        resolve_agent("act").unwrap(),
        Config {
            model: "qwen3.8/qwen3-vl-plus".into(),
            ..Config::default()
        },
        client,
        dir.path().to_path_buf(),
    );

    run(&mut s, "inspect tiny.png".into(), |_| {})
        .await
        .unwrap();

    let reqs = mock.requests();
    assert!(reqs.len() >= 2);
    assert!(
        !reqs[0]
            .tools
            .iter()
            .any(|t| t["function"]["name"] == "view_image"),
        "default multimodal=false must omit view_image schema"
    );
    let wire = opencoder_llm::lower_messages(&reqs[1].messages);
    let tool_msg = wire
        .iter()
        .find(|m| m["role"] == "tool")
        .expect("tool result present");
    let body = tool_msg["content"].as_str().unwrap();
    assert!(
        body.starts_with("[error]") && body.contains("multimodal: false"),
        "hallucinated view_image while multimodal=false must return denial, got: {body}"
    );
    assert!(
        !wire.iter().any(|m| {
            m["content"]
                .as_array()
                .is_some_and(|parts| parts.iter().any(|p| p["type"] == "image_url"))
        }),
        "denied view_image must attach no image_url"
    );
}

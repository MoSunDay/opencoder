//! Image-attachment validation on the web session endpoints.
//!
//! The SPA (and any API client) may send `images` as `data:image/<fmt>;base64`
//! URIs or `http(s)` URLs. Everything else — bare local paths, `file://`,
//! `javascript:`, oversized payloads — must be a structured 400 that happens
//! BEFORE a session input is admitted, and a create request carrying a bad
//! image must not leave an empty session behind. The happy paths pin that a
//! create request's first prompt + images and an image-only prompt both reach
//! the persisted user message as a `ContentBlock::Image`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use base64::Engine as _;
use opencoder_core::{ContentBlock, Message, Role};
use opencoder_llm::{ChatStream, LlmEvent, MockChatClient};
use opencoder_store::{Store, TursoStore};
use serde_json::{json, Value};

mod node_e2e_support;
mod support;

use node_e2e_support::{http, spawn_server, TOKEN};
use support::auth_header;

/// In-memory state + injected mock client (mirrors prompt_delivery_validation).
async fn state() -> Arc<opencoder_web::AppState> {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let mock: Arc<dyn ChatStream> =
        Arc::new(
            MockChatClient::new().with_default(vec![LlmEvent::Completed {
                text: "ok".into(),
                tool_calls: vec![],
                usage: None,
            }]),
        );
    Arc::new(opencoder_web::AppState {
        config_home: None,
        client_override: Some(mock),
        brain: opencoder_web::api_brain::mock_brain(store.clone()),
        store,
        workdir: tempfile::tempdir().unwrap().keep(),
        handles: opencoder_web::handle::new_handle_map(),
        nodes: Arc::new(opencoder_web::nodes_state::NodeHub::new()),
        controls: Arc::new(opencoder_web::control_state::ControlHub::new()),
        team: opencoder_web::team_state::mock(),
        project: opencoder_web::ProjectService::new(),
    })
}

fn png_data_uri() -> String {
    let payload = base64::engine::general_purpose::STANDARD
        .encode([0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    format!("data:image/png;base64,{payload}")
}

/// Call `post_prompt` directly with the given images and return (status, body).
async fn post(
    state: &Arc<opencoder_web::AppState>,
    sid: &str,
    prompt: &str,
    images: Vec<String>,
) -> (StatusCode, Value) {
    let resp = opencoder_web::api::post_prompt(
        State(state.clone()),
        axum::extract::Path(sid.to_string()),
        None,
        axum::Json(opencoder_web::api::PromptBody {
            display: None,
            input_id: None,
            prompt: prompt.into(),
            images,
            delivery: None,
            agent: None,
            model: None,
            skill: None,
        }),
    )
    .await;
    body_of(resp).await
}

/// Call `create_session` with a JSON body (CreateBody is serde-built because
/// its fields stay private) and return (status, body).
async fn create(state: &Arc<opencoder_web::AppState>, body: Value) -> (StatusCode, Value) {
    let parsed: opencoder_web::api::CreateBody = serde_json::from_value(body).unwrap();
    let resp = opencoder_web::api::create_session(State(state.clone()), Some(axum::Json(parsed)))
        .await
        .into_response();
    body_of(resp).await
}

async fn body_of(resp: axum::response::Response) -> (StatusCode, Value) {
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

/// Nothing was admitted for `sid`: no session row and no pending input.
async fn assert_not_admitted(state: &Arc<opencoder_web::AppState>, sid: &str) {
    assert!(
        state.store.get_session(sid).await.unwrap().is_none(),
        "a rejected image must not create a session row"
    );
    for delivery in [
        opencoder_store::Delivery::Steer,
        opencoder_store::Delivery::Queue,
    ] {
        let inputs = state.store.pending_inputs(sid, delivery).await.unwrap();
        assert!(
            inputs.is_empty(),
            "a rejected image must not admit input: {inputs:?}"
        );
    }
}

#[tokio::test]
async fn post_prompt_rejects_a_local_path_image() {
    let state = state().await;
    let (status, v) = post(&state, "s-path", "hi", vec!["/tmp/a.png".into()]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {v}");
    assert_eq!(v["ok"], false);
    let err = v["error"].as_str().unwrap_or_default();
    assert!(
        err.contains("local paths"),
        "error must explain the rule: {err}"
    );
    assert_not_admitted(&state, "s-path").await;
}

#[tokio::test]
async fn post_prompt_rejects_a_file_url() {
    let state = state().await;
    let (status, v) = post(&state, "s-file", "hi", vec!["file:///tmp/a.png".into()]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {v}");
    assert!(v["error"]
        .as_str()
        .unwrap_or_default()
        .contains("local paths"));
    assert_not_admitted(&state, "s-file").await;
}

#[tokio::test]
async fn post_prompt_rejects_too_many_images() {
    let state = state().await;
    let images: Vec<String> = (0..7).map(|_| png_data_uri()).collect();
    let (status, v) = post(&state, "s-many", "hi", images).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {v}");
    assert!(v["error"]
        .as_str()
        .unwrap_or_default()
        .contains("too many images"));
    assert_not_admitted(&state, "s-many").await;
}

#[tokio::test]
async fn post_prompt_accepts_image_only_turn() {
    let state = state().await;
    let uri = png_data_uri();
    let (status, v) = post(&state, "s-image-only", "", vec![uri.clone()]).await;
    assert_eq!(status, StatusCode::OK, "body: {v}");
    assert_eq!(v["ok"], true);
    // Bounded poll until the drain persists the turn.
    for _ in 0..200 {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        if !state
            .store
            .load_messages("s-image-only")
            .await
            .unwrap()
            .is_empty()
        {
            break;
        }
    }
    let msgs: Vec<Message> = state.store.load_messages("s-image-only").await.unwrap();
    let images: Vec<&ContentBlock> = msgs
        .iter()
        .filter(|m| m.role == Role::User)
        .flat_map(|m| m.blocks.iter())
        .filter(|b| matches!(b, ContentBlock::Image { .. }))
        .collect();
    assert_eq!(images.len(), 1, "one image block expected: {msgs:?}");
    match images[0] {
        ContentBlock::Image { url, .. } => assert_eq!(*url, uri),
        _ => unreachable!("filtered to Image blocks above"),
    }
}

#[tokio::test]
async fn create_session_admits_prompt_and_images() {
    let state = state().await;
    let uri = png_data_uri();
    let (status, v) = create(
        &state,
        json!({ "prompt": "describe this", "images": [uri.clone()] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {v}");
    let id = v["id"].as_str().expect("create must return the session id");
    // The create request's first prompt is admitted through post_prompt, so
    // the drain persists it as a user message with an Image block.
    for _ in 0..200 {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        if !state.store.load_messages(id).await.unwrap().is_empty() {
            break;
        }
    }
    let msgs = state.store.load_messages(id).await.unwrap();
    let has_image = msgs
        .iter()
        .filter(|m| m.role == Role::User)
        .flat_map(|m| m.blocks.iter())
        .any(|b| matches!(b, ContentBlock::Image { url, .. } if *url == uri));
    assert!(
        has_image,
        "create must admit the first prompt's image: {msgs:?}"
    );
    assert!(
        msgs.iter().any(|m| m.role == Role::User),
        "create must admit the first prompt at all: {msgs:?}"
    );
}

#[tokio::test]
async fn create_session_rejects_path_images_without_creating_a_session() {
    let state = state().await;
    let (status, v) = create(&state, json!({ "prompt": "hi", "images": ["/tmp/a.png"] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {v}");
    assert_eq!(v["ok"], false);
    let sessions = state
        .store
        .list_sessions(&opencoder_store::SessionFilter::default())
        .await
        .unwrap();
    assert!(
        sessions.is_empty(),
        "a rejected create must not leave an empty session: {sessions:?}"
    );
}

/// The route limit is real: 36 MiB + 1 byte must answer 413 from a live
/// server (base64 images are far larger than the axum default 2 MiB).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_body_is_413() {
    let server = spawn_server().await;
    let sid = "s-oversized";
    let payload = vec![b'a'; opencoder_web::api_images::IMAGE_BODY_LIMIT + 1];
    let (name, value) = auth_header(TOKEN);
    let resp = http()
        .post(format!("{}/api/sessions/{sid}/prompt", server.base))
        .header(name, value)
        .header("content-type", "application/json")
        .body(payload)
        .send()
        .await
        .expect("server must answer");
    assert_eq!(resp.status().as_u16(), 413, "body limit must be enforced");
}

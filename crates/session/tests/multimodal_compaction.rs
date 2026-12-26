//! Post-compaction & resume consistency for `multimodal` (`view_image` prompt,
//! tool schema, preserved images, and token estimation parity).

use std::collections::HashMap;
use std::sync::Arc;

use opencoder_core::{resolve_agent, Config};
use opencoder_llm::{ChatStream, CompletedToolCall, LlmEvent, MockChatClient, Usage};
use opencoder_session::compaction::compact;
use opencoder_session::prompt::{build_system_with_config, MULTIMODAL_VIEW_IMAGE_HINT};
use opencoder_session::tools::{estimate_tool_schema_tokens_for_config, registry};
use opencoder_session::{resume, run, SessionState};
use opencoder_store::{SessionMeta, Store, TursoStore};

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
        tool_calls: Vec::new(),
        usage: Some(Usage {
            input_tokens: 12,
            output_tokens: 6,
            total_tokens: 18,
            ..Default::default()
        }),
    }
}

fn view_image_turn() -> LlmEvent {
    LlmEvent::Completed {
        text: "inspecting image".into(),
        tool_calls: vec![CompletedToolCall {
            id: "vi-compact-1".into(),
            name: "view_image".into(),
            input: serde_json::json!({"path": "tiny.png"}),
        }],
        usage: None,
    }
}

fn has_tool(req: &opencoder_llm::ChatRequest, name: &str) -> bool {
    req.tools.iter().any(|t| t["function"]["name"] == name)
}

fn has_image_url(req: &opencoder_llm::ChatRequest) -> bool {
    opencoder_llm::lower_messages(&req.messages)
        .iter()
        .any(|m| {
            m["role"] == "user"
                && m["content"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|p| p["type"] == "image_url"))
        })
}

fn multimodal_cfg() -> Config {
    let mut cfg = Config {
        model: "main/vision".into(),
        multimodal: Some(true),
        ..Config::default()
    };
    cfg.compaction.tail_turns = 1;
    cfg
}

#[tokio::test]
async fn view_image_persists_across_compaction_and_resume_with_consistent_prompt_and_tools() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("tiny.png"), TINY_PNG).unwrap();
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: "mm-cmp-1".into(),
            agent: Some("act".into()),
            model: Some("main/vision".into()),
            created_at: 0,
            updated_at: 0,
            ..Default::default()
        })
        .await
        .unwrap();

    let mock = Arc::new(
        MockChatClient::new()
            // Run 1: view_image call + answer
            .push_script(vec![view_image_turn()])
            .push_script(vec![done("checked tiny.png")])
            // Run 2: follow-up turn so head (turn 1) compacts while tail (turn 2) remains
            .push_script(vec![done("noted")])
            // Compaction summarizer call (must receive stripped images!)
            .push_script(vec![done("Summary: inspected tiny.png (1x1 png).")])
            // Run 3: post-compaction turn in live session
            .push_script(vec![done("post-compaction ok")]),
    );
    let client: Arc<dyn ChatStream> = mock.clone();
    let mut session = SessionState::new(
        "mm-cmp-1",
        resolve_agent("act").unwrap(),
        multimodal_cfg(),
        client,
        dir.path().to_path_buf(),
    )
    .with_store(store.clone());

    run(&mut session, "check tiny.png".into(), |_| {})
        .await
        .unwrap();
    run(&mut session, "continue".into(), |_| {}).await.unwrap();

    let summary = compact(&mut session, &HashMap::new(), &mut |_| {})
        .await
        .unwrap()
        .expect("compaction must produce summary");
    assert!(summary.contains("tiny.png"));
    assert!(
        session.messages[0].has_image(),
        "compacted summary message must preserve view_image image"
    );

    run(&mut session, "what did we see?".into(), |_| {})
        .await
        .unwrap();

    let reqs = mock.requests();
    assert_eq!(reqs.len(), 5, "2(run1) + 1(run2) + 1(compact) + 1(run3)");

    // Compaction summarizer request (reqs[3]) must strip image_url so small_model never 400s.
    assert!(
        !has_image_url(&reqs[3]),
        "compaction summarizer input must strip image_url parts"
    );

    // Post-compaction live request (reqs[4]) keeps identical view_image prompt, tool schema, and image_url.
    let pre_sys = reqs[0].messages[0].text();
    let post_sys = reqs[4].messages[0].text();
    assert_eq!(
        pre_sys, post_sys,
        "system prompt must stay byte-identical before and after compaction"
    );
    assert!(post_sys.contains(MULTIMODAL_VIEW_IMAGE_HINT));
    assert!(has_tool(&reqs[4], "view_image"));
    assert!(
        has_image_url(&reqs[4]),
        "post-compaction request must retain preserved image_url"
    );

    // Resume from Turso store and run another turn: must keep exact same prompt + tools + image.
    let resume_mock = Arc::new(MockChatClient::new().push_script(vec![done("resumed ok")]));
    let mut resumed = resume(
        store,
        "mm-cmp-1",
        multimodal_cfg(),
        resume_mock.clone(),
        dir.path().to_path_buf(),
    )
    .await
    .expect("resume succeeds");
    run(&mut resumed, "after resume".into(), |_| {})
        .await
        .unwrap();

    let res_reqs = resume_mock.requests();
    assert_eq!(res_reqs.len(), 1);
    assert_eq!(res_reqs[0].messages[0].text(), pre_sys);
    assert!(has_tool(&res_reqs[0], "view_image"));
    assert!(
        has_image_url(&res_reqs[0]),
        "resumed post-compaction session must retain persisted summary_images"
    );
}

#[tokio::test]
async fn config_toggle_updates_prompt_tools_and_token_budget_consistently() {
    let dir = tempfile::tempdir().unwrap();
    let agent = resolve_agent("act").unwrap();
    let reg = registry();
    let cfg_off = Config {
        model: "main/model".into(),
        ..Config::default()
    };
    let cfg_on = Config {
        model: "main/model".into(),
        multimodal: Some(true),
        ..Config::default()
    };

    let sys_off = build_system_with_config(&agent, &cfg_off, dir.path(), None, None).text();
    let sys_on = build_system_with_config(&agent, &cfg_on, dir.path(), None, None).text();
    let tok_off = opencoder_llm::estimate(&sys_off)
        + estimate_tool_schema_tokens_for_config(&agent, &cfg_off, None, &reg);
    let tok_on = opencoder_llm::estimate(&sys_on)
        + estimate_tool_schema_tokens_for_config(&agent, &cfg_on, None, &reg);
    let delta = tok_on.saturating_sub(tok_off);
    assert!(
        delta > 0 && delta <= 140,
        "enabling multimodal should add compact prompt+schema overhead (1..=140 tokens), got {delta}"
    );

    // Flipping multimodal off mid-session immediately removes view_image on the next turn.
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![done("turn 1 on")])
            .push_script(vec![done("turn 2 off")]),
    );
    let mut session = SessionState::new(
        "mm-toggle-mid",
        agent,
        cfg_on,
        mock.clone(),
        dir.path().to_path_buf(),
    );
    run(&mut session, "first".into(), |_| {}).await.unwrap();
    session.config.multimodal = Some(false);
    run(&mut session, "second".into(), |_| {}).await.unwrap();

    let reqs = mock.requests();
    assert_eq!(reqs.len(), 2);
    assert!(has_tool(&reqs[0], "view_image"));
    assert!(reqs[0].messages[0]
        .text()
        .contains(MULTIMODAL_VIEW_IMAGE_HINT));
    assert!(!has_tool(&reqs[1], "view_image"));
    assert!(!reqs[1].messages[0].text().contains("view_image"));
}

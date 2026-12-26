//! Multimodal (`multimodal` config) system prompt injection and subagent
//! inheritance tests (`explore` / `build` vs `sidecar` / `workflow`).

use std::sync::Arc;

use opencoder_core::{resolve_agent, Config, ModeConfig, ModesConfig};
use opencoder_llm::{ChatStream, CompletedToolCall, LlmEvent, MockChatClient, Usage};
use opencoder_session::prompt::{build_system_with_config, MULTIMODAL_VIEW_IMAGE_HINT};
use opencoder_session::{run, SessionState};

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
            input_tokens: 10,
            output_tokens: 5,
            total_tokens: 15,
            ..Default::default()
        }),
    }
}

fn task_call(id: &str, subagent_type: &str, prompt: &str) -> LlmEvent {
    LlmEvent::Completed {
        text: "delegating".into(),
        tool_calls: vec![CompletedToolCall {
            id: id.into(),
            name: "task".into(),
            input: serde_json::json!({
                "description": "inspect image",
                "prompt": prompt,
                "subagent_type": subagent_type,
            }),
        }],
        usage: None,
    }
}

fn view_image_call(id: &str, path: &str) -> LlmEvent {
    LlmEvent::Completed {
        text: "viewing".into(),
        tool_calls: vec![CompletedToolCall {
            id: id.into(),
            name: "view_image".into(),
            input: serde_json::json!({"path": path}),
        }],
        usage: None,
    }
}

fn has_tool(req: &opencoder_llm::ChatRequest, name: &str) -> bool {
    req.tools.iter().any(|t| t["function"]["name"] == name)
}

#[test]
fn multimodal_hint_respects_token_budget_and_excludes_sidecar_and_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let off = Config::default();
    let on = Config {
        multimodal: Some(true),
        ..Config::default()
    };

    let hint_tokens = opencoder_llm::estimate(MULTIMODAL_VIEW_IMAGE_HINT);
    assert!(
        hint_tokens > 0 && hint_tokens <= 20,
        "multimodal prompt hint must stay ultra-compact (<=20 tokens), got {hint_tokens}"
    );

    for name in ["act", "plan", "command", "explore", "build"] {
        let agent = resolve_agent(name).unwrap();
        let sys_off = build_system_with_config(&agent, &off, dir.path(), None, None).text();
        let sys_on = build_system_with_config(&agent, &on, dir.path(), None, None).text();
        assert!(
            !sys_off.contains("view_image"),
            "{name} must not mention view_image when multimodal=false"
        );
        assert!(
            sys_on.contains(MULTIMODAL_VIEW_IMAGE_HINT),
            "{name} must inject view_image hint when multimodal=true"
        );
    }

    for blocked in ["sidecar", "workflow"] {
        let agent = resolve_agent(blocked).unwrap();
        let sys_on = build_system_with_config(&agent, &on, dir.path(), None, None).text();
        assert!(
            !sys_on.contains("view_image"),
            "{blocked} must never receive view_image prompt hint"
        );
    }
}

#[tokio::test]
async fn multimodal_off_omits_view_image_from_parent_and_subagent() {
    let dir = tempfile::tempdir().unwrap();
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![task_call("t-off-1", "explore", "check repo")])
            .push_script(vec![done("explore done")])
            .push_script(vec![done("parent done")]),
    );
    let client: Arc<dyn ChatStream> = mock.clone();
    let mut session = SessionState::new(
        "mm-off-sub",
        resolve_agent("act").unwrap(),
        Config {
            model: "main/model".into(),
            ..Config::default()
        },
        client,
        dir.path().to_path_buf(),
    );

    run(&mut session, "delegate check".into(), |_| {})
        .await
        .unwrap();

    let reqs = mock.requests();
    assert_eq!(reqs.len(), 3, "parent + child + parent final");
    for (idx, req) in reqs.iter().enumerate() {
        assert!(
            !has_tool(req, "view_image"),
            "request {idx} must omit view_image schema when multimodal=false"
        );
        assert!(
            !req.messages[0].text().contains("view_image"),
            "request {idx} system prompt must omit view_image when multimodal=false"
        );
    }
}

#[tokio::test]
async fn multimodal_on_injects_view_image_into_parent_and_explore_and_build_subagents() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("tiny.png"), TINY_PNG).unwrap();

    let mock = Arc::new(
        MockChatClient::new()
            // 0: parent dispatches explore subagent
            .push_script(vec![task_call("t-exp-1", "explore", "inspect tiny.png")])
            // 1: explore calls view_image
            .push_script(vec![view_image_call("vi-sub-1", "tiny.png")])
            // 2: explore completes after seeing image
            .push_script(vec![done("saw 1x1 png")])
            // 3: parent dispatches build subagent
            .push_script(vec![task_call("t-bld-1", "build", "verify tiny.png")])
            // 4: build completes
            .push_script(vec![done("build verified")])
            // 5: parent completes
            .push_script(vec![done("all done")]),
    );
    let client: Arc<dyn ChatStream> = mock.clone();
    let mut session = SessionState::new(
        "mm-on-sub",
        resolve_agent("act").unwrap(),
        Config {
            model: "main/vision".into(),
            multimodal: Some(true),
            ..Config::default()
        },
        client,
        dir.path().to_path_buf(),
    );

    run(&mut session, "delegate image inspection".into(), |_| {})
        .await
        .unwrap();

    let reqs = mock.requests();
    assert_eq!(
        reqs.len(),
        6,
        "expected 6 LLM rounds across parent+explore+build"
    );

    // Parent (0), explore (1, 2), and build (4) all get view_image in prompt & tools.
    for idx in [0usize, 1, 2, 4] {
        assert!(
            has_tool(&reqs[idx], "view_image"),
            "request {idx} must expose view_image tool"
        );
        assert!(
            reqs[idx].messages[0]
                .text()
                .contains(MULTIMODAL_VIEW_IMAGE_HINT),
            "request {idx} system prompt must carry view_image hint"
        );
    }

    // Explore's second turn (reqs[2]) must receive the rehomed multimodal image_url.
    let wire = opencoder_llm::lower_messages(&reqs[2].messages);
    assert!(
        wire.iter().any(|m| {
            m["role"] == "user"
                && m["content"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|p| p["type"] == "image_url"))
        }),
        "explore subagent view_image output must lower to image_url on next request"
    );
}

#[tokio::test]
async fn mode_scoped_multimodal_propagates_to_subagents() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        model: "main/vision".into(),
        modes: ModesConfig {
            shared: ModeConfig {
                multimodal: Some(false),
                ..Default::default()
            },
            act: Some(ModeConfig {
                multimodal: Some(true),
                ..Default::default()
            }),
            plan: Some(ModeConfig {
                multimodal: Some(false),
                ..Default::default()
            }),
        },
        ..Config::default()
    };

    // Act session (modes.act.multimodal = true) -> explore child inherits true.
    let mock_act = Arc::new(
        MockChatClient::new()
            .push_script(vec![task_call("t-act", "explore", "check")])
            .push_script(vec![done("child ok")])
            .push_script(vec![done("parent ok")]),
    );
    let mut act_session = SessionState::new(
        "mm-mode-act",
        resolve_agent("act").unwrap(),
        cfg.clone(),
        mock_act.clone(),
        dir.path().to_path_buf(),
    );
    run(&mut act_session, "go".into(), |_| {}).await.unwrap();
    let act_reqs = mock_act.requests();
    assert_eq!(act_reqs.len(), 3);
    assert!(has_tool(&act_reqs[1], "view_image"));
    assert!(act_reqs[1].messages[0]
        .text()
        .contains(MULTIMODAL_VIEW_IMAGE_HINT));

    // Plan session (modes.plan.multimodal = false) -> explore child inherits false.
    let mock_plan = Arc::new(
        MockChatClient::new()
            .push_script(vec![task_call("t-plan", "explore", "check")])
            .push_script(vec![done("child ok")])
            .push_script(vec![done("parent ok")]),
    );
    let mut plan_session = SessionState::new(
        "mm-mode-plan",
        resolve_agent("plan").unwrap(),
        cfg,
        mock_plan.clone(),
        dir.path().to_path_buf(),
    );
    run(&mut plan_session, "plan".into(), |_| {}).await.unwrap();
    let plan_reqs = mock_plan.requests();
    assert_eq!(plan_reqs.len(), 3);
    assert!(!has_tool(&plan_reqs[1], "view_image"));
    assert!(!plan_reqs[1].messages[0].text().contains("view_image"));
}

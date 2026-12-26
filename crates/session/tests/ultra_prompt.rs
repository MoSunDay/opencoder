//! Ultra config (`ultra: true`) low-token subagent encouragement directive tests:
//! token budget, plan/task-plan build-stripping isolation, subagent=false gate,
//! subagent/workflow exclusion, and post-compaction consistency.

use std::collections::HashMap;
use std::sync::Arc;

use opencoder_core::{resolve_agent, Config, ModeConfig, ModesConfig};
use opencoder_llm::{ChatStream, CompletedToolCall, LlmEvent, MockChatClient, Usage};
use opencoder_session::compaction::compact;
use opencoder_session::prompt::{
    build_system_with_config, ultra_subagent_directive, MULTIMODAL_VIEW_IMAGE_HINT,
    ULTRA_SUBAGENT_HINT_ACT, ULTRA_SUBAGENT_HINT_PLAN,
};
use opencoder_session::{run, SessionState};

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

fn task_call(id: &str) -> LlmEvent {
    LlmEvent::Completed {
        text: "delegating".into(),
        tool_calls: vec![CompletedToolCall {
            id: id.into(),
            name: "task".into(),
            input: serde_json::json!({
                "description": "explore repo",
                "prompt": "inspect layout",
                "subagent_type": "explore",
            }),
        }],
        usage: None,
    }
}

#[test]
fn ultra_and_multimodal_prompt_deltas_stay_within_strict_token_budgets() {
    let dir = tempfile::tempdir().unwrap();
    let act = resolve_agent("act").unwrap();
    let plan = resolve_agent("plan").unwrap();
    let base_cfg = Config::default();
    let ultra_cfg = Config {
        ultra: Some(true),
        ..Config::default()
    };
    let mm_cfg = Config {
        multimodal: Some(true),
        ..Config::default()
    };

    let act_base_tok = opencoder_llm::estimate(
        &build_system_with_config(&act, &base_cfg, dir.path(), None, None).text(),
    );
    let act_ultra_tok = opencoder_llm::estimate(
        &build_system_with_config(&act, &ultra_cfg, dir.path(), None, None).text(),
    );
    let plan_base_tok = opencoder_llm::estimate(
        &build_system_with_config(&plan, &base_cfg, dir.path(), None, None).text(),
    );
    let plan_ultra_tok = opencoder_llm::estimate(
        &build_system_with_config(&plan, &ultra_cfg, dir.path(), None, None).text(),
    );
    let act_mm_tok = opencoder_llm::estimate(
        &build_system_with_config(&act, &mm_cfg, dir.path(), None, None).text(),
    );

    let act_ultra_delta = act_ultra_tok.saturating_sub(act_base_tok);
    let plan_ultra_delta = plan_ultra_tok.saturating_sub(plan_base_tok);
    let mm_delta = act_mm_tok.saturating_sub(act_base_tok);

    assert!(
        act_ultra_delta > 0 && act_ultra_delta <= 30,
        "act ultra prompt delta must be <=30 tokens, got {act_ultra_delta}"
    );
    assert!(
        plan_ultra_delta > 0 && plan_ultra_delta <= 30,
        "plan ultra prompt delta must be <=30 tokens, got {plan_ultra_delta}"
    );
    assert!(
        mm_delta > 0 && mm_delta <= 20,
        "multimodal prompt delta must be <=20 tokens, got {mm_delta}"
    );
}

#[test]
fn ultra_respects_plan_task_plan_subagent_gate_and_non_primary_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let on = Config {
        ultra: Some(true),
        ..Config::default()
    };
    let off = Config::default();
    let no_sub = Config {
        ultra: Some(true),
        subagent: Some(false),
        ..Config::default()
    };

    let act = resolve_agent("act").unwrap();
    let plan = resolve_agent("plan").unwrap();
    let command = resolve_agent("command").unwrap();

    // Off -> 0 injection
    assert!(
        !build_system_with_config(&act, &off, dir.path(), None, None)
            .text()
            .contains("Ultra:")
    );

    // Act / Command -> full act ultra hint
    assert!(build_system_with_config(&act, &on, dir.path(), None, None)
        .text()
        .contains(ULTRA_SUBAGENT_HINT_ACT));
    assert!(
        build_system_with_config(&command, &on, dir.path(), None, None)
            .text()
            .contains(ULTRA_SUBAGENT_HINT_ACT)
    );

    // Plan -> read-only hint, ZERO mention of `build`
    let plan_text = build_system_with_config(&plan, &on, dir.path(), None, None).text();
    assert!(plan_text.contains(ULTRA_SUBAGENT_HINT_PLAN));
    assert!(
        !plan_text.contains("`build`") && !plan_text.contains("'build'"),
        "plan ultra prompt must never advertise build subagent: {plan_text}"
    );

    // Act + active task-plan skill -> read-only hint, ZERO mention of `build`
    let task_plan_body = "> Source: /home/u/.opencoder/skills/task-plan/SKILL.md\n\nplan body";
    let tp_text =
        build_system_with_config(&act, &on, dir.path(), None, Some(task_plan_body)).text();
    assert!(tp_text.contains(ULTRA_SUBAGENT_HINT_PLAN));
    assert!(
        !tp_text.contains("`build`") && !tp_text.contains("'build'"),
        "act+task-plan ultra prompt must never advertise build subagent"
    );

    // subagent=false -> suppressed (no contradictory guidance)
    assert!(ultra_subagent_directive(&act, &no_sub, false).is_none());
    assert!(
        !build_system_with_config(&act, &no_sub, dir.path(), None, None)
            .text()
            .contains("Ultra:")
    );

    // Subagents and workflow -> never injected
    for excluded in ["explore", "build", "sidecar", "workflow"] {
        let ag = resolve_agent(excluded).unwrap();
        assert!(
            ultra_subagent_directive(&ag, &on, false).is_none(),
            "{excluded} must never receive ultra subagent directive"
        );
        assert!(!build_system_with_config(&ag, &on, dir.path(), None, None)
            .text()
            .contains("Ultra:"));
    }
}

#[tokio::test]
async fn ultra_persists_across_compaction_and_does_not_leak_into_spawned_subagents() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config {
        model: "main/model".into(),
        multimodal: Some(true),
        modes: ModesConfig {
            act: Some(ModeConfig {
                ultra: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Config::default()
    };
    cfg.compaction.tail_turns = 1;

    let mock = Arc::new(
        MockChatClient::new()
            // Run 1: parent spawns explore subagent -> explore finishes -> parent finishes
            .push_script(vec![task_call("t-ultra-1")])
            .push_script(vec![done("explore finished")])
            .push_script(vec![done("parent turn 1")])
            // Run 2: second turn so compaction has head+tail
            .push_script(vec![done("parent turn 2")])
            // Compaction summarizer
            .push_script(vec![done("Summary of work.")])
            // Run 3: post-compaction parent turn
            .push_script(vec![done("post-compaction done")]),
    );
    let client: Arc<dyn ChatStream> = mock.clone();
    let mut session = SessionState::new(
        "ultra-cmp-1",
        resolve_agent("act").unwrap(),
        cfg,
        client,
        dir.path().to_path_buf(),
    );

    run(&mut session, "start".into(), |_| {}).await.unwrap();
    run(&mut session, "next".into(), |_| {}).await.unwrap();
    compact(&mut session, &HashMap::new(), &mut |_| {})
        .await
        .unwrap()
        .expect("compaction summary");
    run(&mut session, "after compact".into(), |_| {})
        .await
        .unwrap();

    let reqs = mock.requests();
    assert_eq!(reqs.len(), 6);

    // Parent turn 1 (reqs[0]): carries BOTH multimodal and ultra hints.
    let parent_sys = reqs[0].messages[0].text();
    assert!(parent_sys.contains(MULTIMODAL_VIEW_IMAGE_HINT));
    assert!(parent_sys.contains(ULTRA_SUBAGENT_HINT_ACT));

    // Spawned explore child (reqs[1]): inherits multimodal view_image hint,
    // but must NOT receive Ultra subagent-spawning hint (subagents cannot spawn tasks).
    let child_sys = reqs[1].messages[0].text();
    assert!(child_sys.contains(MULTIMODAL_VIEW_IMAGE_HINT));
    assert!(!child_sys.contains("Ultra:"));

    // Post-compaction parent turn (reqs[5]): byte-identical system prompt.
    assert_eq!(reqs[5].messages[0].text(), parent_sys);
}

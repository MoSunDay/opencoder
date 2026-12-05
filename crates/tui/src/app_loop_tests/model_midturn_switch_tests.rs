//! Mid-turn `/model` selection on the UI side: the ack-free push onto the
//! session's `ModelSwitchQueue` with an immediate display commit, the
//! `SessionEvent::ModelOverrideApplied` fold that reconciles that commit with
//! the runner's verdict, and the refusal / error markers. The runner half
//! (apply after the current LLM request, `ModelSwitch` then
//! `ModelOverrideApplied`) is covered by `crates/session/tests/model_switch_mid_turn.rs`.
//!
//! Contract: a pick made while a turn runs is shown at once — the next request
//! already uses it, so the title must not lag a round behind the runtime —
//! and the runner's verdict only drops the bookkeeping entry (applied) or
//! restores the pre-pick snapshot (refused). The "switched" hint ("the next
//! request uses it") is a TRANSIENT notice (`pending_notice_lines`: rendered
//! by `flatten_with` below the transcript, omitted from `flatten_for_copy`)
//! that travels with the pick and is gone once the verdict folds; only
//! failures (a refused pick, a wire key outside Act/Plan) and verdicts
//! without a queued pick become transcript markers.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use opencoder_core::{Config, ConfigMode};
use opencoder_session::{ModelSwitchQueue, SessionEvent};
use opencoder_store::{Store, TursoStore};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TryRecvError;
use tokio_util::sync::CancellationToken;

use super::HOME_TEST_LOCK;
use super::config_busy_gate_tests::{config, notice_texts, press};
use crate::app::app_loop::*;
use crate::chat::{ChatBlock, ChatView};
use crate::model_menu::{ModelMenu, ProviderList};
use crate::model_session_switch::{
    commit_model_override, commit_session_switch, queue_session_switch,
};
use crate::worker::{UiCmd, UiEvent};

fn markers(chat: &ChatView) -> Vec<String> {
    chat.blocks
        .iter()
        .filter_map(|block| match block {
            ChatBlock::Marker(lines) => Some(
                lines
                    .iter()
                    .flat_map(|line| line.spans.iter())
                    .map(|span| span.content.as_ref())
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

fn enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())
}

/// Fold one `ModelOverrideApplied` through the real `fold_ui_events`, exactly
/// like the app loop does when the runner finished an LLM round. Returns
/// nothing else was drained or quit: the fold is a pure display commit.
async fn fold_applied(
    chat: &mut ChatView,
    config: &Config,
    mode: &str,
    model: &str,
    error: Option<&str>,
) {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(64);
    let (_evt_tx, mut evt_rx) = mpsc::channel::<UiEvent>(64);
    let mut queue_items = Vec::new();
    let mut plan_skill_active = false;
    let mut admit = crate::queue_admitter::AdmitUiState::default();
    let mut running = true;
    let mut cancelled = false;
    let mut drain_pending = false;
    let mut skip_next_render = false;
    let mut follow = true;
    let mut cancel = CancellationToken::new();
    let mut turn_gen = 0u64;
    let mut notepad: Option<crate::notepad::NotepadView> = None;
    let mut question_menu: Option<crate::question_menu::QuestionMenu> = None;
    let question_hub = Arc::new(opencoder_session::QuestionHub::new());
    let mut reset = crate::reset_rebuild::ResetRebuildState::default();

    let flow = fold_ui_events(
        Some(UiEvent::Session(SessionEvent::ModelOverrideApplied {
            mode: mode.to_string(),
            model: model.to_string(),
            error: error.map(str::to_string),
        })),
        chat,
        config,
        &store,
        "mid-turn-model-session",
        &mut queue_items,
        &mut plan_skill_active,
        &mut admit,
        &mut running,
        &mut cancelled,
        &mut drain_pending,
        &mut skip_next_render,
        &mut follow,
        &cmd_tx,
        &mut cancel,
        &mut turn_gen,
        &mut evt_rx,
        &mut notepad,
        &mut question_menu,
        &question_hub,
        &mut reset,
    )
    .await;

    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(
        running && !drain_pending,
        "an applied pick is not a turn boundary"
    );
    assert!(matches!(evt_rx.try_recv(), Err(TryRecvError::Empty)));
    assert!(
        matches!(cmd_rx.try_recv(), Err(TryRecvError::Empty)),
        "the fold sends no worker command"
    );
}

/// The full UI round trip for a mid-turn Act pick: `Enter` arms the prompt,
/// `n` queues the pick on the session queue (no worker command) and commits
/// the display at once with a transient "switched" notice (no marker); the
/// runner's `ModelOverrideApplied` then only drops the pending entry and its
/// notice; no marker at all, the same display end state as the idle
/// `ApplySession` path.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn queued_selection_commits_display_at_once_and_the_verdict_only_reconciles() {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let workdir = tmp.path();
    let queue = ModelSwitchQueue::default();
    let chat = ChatView {
        agent: "act".into(),
        ..Default::default()
    };
    let list = Some(ModelMenu::List(ProviderList::new(&config())));

    let (flow, menu, _, chat, _, command) =
        press(true, enter(), list, chat, workdir, false, &queue).await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_some(), "arming the prompt is local");
    assert!(command.is_none());
    assert!(markers(&chat).is_empty(), "no marker for a local key");

    let n_key = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::empty());
    let (flow, menu, outer, mut chat, client_changed, command) =
        press(true, n_key, menu, chat, workdir, false, &queue).await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_none(), "the consumed prompt closes");
    assert!(
        command.is_none(),
        "the pick travels on the queue, not the worker"
    );
    assert!(!client_changed, "a model-only pick keeps the client");
    assert_eq!(
        opencoder_session::drain_round_boundaries(&queue)
            .into_iter()
            .map(|boundary| boundary.model_pick())
            .collect::<Vec<_>>(),
        vec![Some((
            ConfigMode::Act,
            "deepseek/deepseek-chat".to_string()
        ))]
    );
    // Committed at once: the next request already uses the pick.
    let overrides = chat
        .model_overrides
        .as_ref()
        .expect("committed at queue time");
    assert_eq!(
        overrides.get(ConfigMode::Act),
        Some("deepseek/deepseek-chat"),
        "the pick lands in the Act slot"
    );
    // Legacy-row conversion (same rule as `SessionState::update_mode_model`):
    // the first selection pins the other modes to the previous base.
    assert_eq!(
        overrides.get(ConfigMode::Plan),
        Some(config().model.as_str()),
        "unselected Plan is pinned to the legacy base"
    );
    assert_eq!(chat.shared_model, config().model, "Shared is never a pick");
    assert_eq!(
        chat.model, "deepseek/deepseek-chat",
        "Act chat follows the pick"
    );
    assert_eq!(
        chat.pending_model_picks.len(),
        1,
        "one bookkeeping entry waits for the runner's verdict"
    );
    // The hint is transient UI, not a transcript marker: it renders below
    // the transcript (`pending_notice_lines`) and leaves with the pick.
    let notices = notice_texts(&chat);
    assert_eq!(notices.len(), 1, "one transient notice: {notices:?}");
    assert!(
        notices[0].contains("[/model] Act switched (session only) \u{2192} deepseek/deepseek-chat"),
        "{notices:?}"
    );
    assert!(
        notices[0].contains("the next request uses it"),
        "{notices:?}"
    );
    assert!(
        notices[0].contains("in-flight request finishes on the previous model"),
        "{notices:?}"
    );
    assert!(
        markers(&chat).is_empty(),
        "the hint is transient UI, not a transcript marker: {:?}",
        markers(&chat)
    );
    assert_eq!(
        outer.model, "openai/gpt-4o-mini",
        "session-only: no config write"
    );

    // The runner applied it: the display already matches, so only the
    // bookkeeping entry (and with it the notice) goes; nothing is announced
    // as a marker.
    fold_applied(&mut chat, &config(), "act", "deepseek/deepseek-chat", None).await;
    assert!(chat.pending_model_picks.is_empty(), "entry dropped");
    assert_eq!(
        chat.model_overrides
            .as_ref()
            .and_then(|o| o.get(ConfigMode::Act)),
        Some("deepseek/deepseek-chat")
    );
    assert_eq!(chat.model, "deepseek/deepseek-chat");
    assert!(
        notice_texts(&chat).is_empty(),
        "the notice leaves with the pick: {:?}",
        notice_texts(&chat)
    );
    assert!(
        markers(&chat).is_empty(),
        "the verdict never turns the hint into a marker: {:?}",
        markers(&chat)
    );
}

/// A plan pick lands in the Plan slot; an Act chat keeps its own model while
/// the display copy still records the Plan override. Driven through the queue
/// (immediate commit) and confirmed through the fold.
#[tokio::test]
async fn plan_pick_only_moves_the_plan_slot() {
    let config = config();
    let mut chat = ChatView {
        agent: "act".into(),
        ..Default::default()
    };
    queue_session_switch(
        serde_json::json!({"modes":{"plan":{"model":"two/plan"}}}),
        &ModelSwitchQueue::default(),
        &mut chat,
        &config,
    );
    assert_eq!(chat.model, config.model, "Act chat keeps the Act model");
    assert_eq!(chat.pending_model_picks.len(), 1);
    fold_applied(&mut chat, &config, "plan", "two/plan", None).await;
    let overrides = chat.model_overrides.as_ref().expect("committed");
    assert_eq!(overrides.get(ConfigMode::Plan), Some("two/plan"));
    assert_eq!(overrides.get(ConfigMode::Act), Some(config.model.as_str()));
    assert_eq!(chat.model, config.model, "Act chat keeps the Act model");
    assert_eq!(chat.shared_model, config.model);
    assert!(chat.pending_model_picks.is_empty());
}

/// A verdict without a matching queued pick (another frontend, a rebuilt
/// view) commits right in the fold like the idle path and says so.
#[tokio::test]
async fn verdict_without_a_queued_pick_commits_in_the_fold() {
    let config = config();
    let mut chat = ChatView {
        agent: "act".into(),
        ..Default::default()
    };
    fold_applied(&mut chat, &config, "plan", "two/plan", None).await;
    let overrides = chat.model_overrides.as_ref().expect("committed");
    assert_eq!(overrides.get(ConfigMode::Plan), Some("two/plan"));
    assert_eq!(overrides.get(ConfigMode::Act), Some(config.model.as_str()));
    assert_eq!(chat.model, config.model, "Act chat keeps the Act model");
    assert_eq!(chat.shared_model, config.model);
}

/// A refused pick puts every display field back to the pre-pick snapshot
/// (model, shared model, overrides) and explains that the runtime is
/// unchanged; the optimistic commit never outlives the refusal. Its
/// transient notice leaves with the pick while the failure becomes a marker.
#[tokio::test]
async fn refused_pick_restores_the_pre_pick_display() {
    let config = config();
    let queue = ModelSwitchQueue::default();
    let mut chat = ChatView {
        agent: "act".into(),
        model: config.model.clone(),
        shared_model: config.model.clone(),
        ..Default::default()
    };
    // A first, confirmed pick shows the snapshot is the state right before
    // THIS pick, not the session's initial state.
    queue_session_switch(
        serde_json::json!({"modes":{"plan":{"model":"openai/plan-1"}}}),
        &queue,
        &mut chat,
        &config,
    );
    assert_eq!(notice_texts(&chat).len(), 1, "one notice per queued pick");
    fold_applied(&mut chat, &config, "plan", "openai/plan-1", None).await;
    assert!(
        notice_texts(&chat).is_empty(),
        "the confirmed pick's notice leaves with it: {:?}",
        notice_texts(&chat)
    );
    queue_session_switch(
        serde_json::json!({"modes":{"act":{"model":"two/act"}}}),
        &queue,
        &mut chat,
        &config,
    );
    assert_eq!(chat.model, "two/act", "committed optimistically");
    assert_eq!(chat.pending_model_picks.len(), 1);
    assert_eq!(notice_texts(&chat).len(), 1);

    fold_applied(
        &mut chat,
        &config,
        "act",
        "two/act",
        Some("injected override failure"),
    )
    .await;

    assert!(
        chat.pending_model_picks.is_empty(),
        "the refused entry is dropped"
    );
    assert_eq!(chat.model, config.model, "Act display rolled back");
    assert_eq!(chat.shared_model, config.model);
    let overrides = chat
        .model_overrides
        .as_ref()
        .expect("earlier pick survives");
    assert_eq!(
        overrides.get(ConfigMode::Act),
        Some(config.model.as_str()),
        "the refused pick is gone (legacy conversion keeps Act on the base)"
    );
    assert_eq!(
        overrides.get(ConfigMode::Plan),
        Some("openai/plan-1"),
        "the earlier confirmed pick stays"
    );
    let text = markers(&chat).join("\n");
    assert!(
        text.contains(
            "[/model] session-only change failed: injected override failure; runtime unchanged"
        ),
        "{text}"
    );
    assert!(
        notice_texts(&chat).is_empty(),
        "the refused pick's notice leaves with it: {:?}",
        notice_texts(&chat)
    );
    assert_eq!(
        markers(&chat)
            .iter()
            .filter(|line| line.contains("switched"))
            .count(),
        0,
        "queued picks announce through transient notices, never markers: {text}"
    );
    assert_eq!(
        markers(&chat).len(),
        1,
        "only the failure marker remains: {text}"
    );
}

/// Chained picks roll back in submission order: when the first of three is
/// refused, its snapshot is restored and the two picks queued behind it (which
/// the runtime applied regardless) are re-applied on top. Later verdicts then
/// only drop their entries.
#[tokio::test]
async fn chained_picks_roll_back_in_submission_order() {
    let config = config();
    let queue = ModelSwitchQueue::default();
    let mut chat = ChatView {
        agent: "act".into(),
        model: config.model.clone(),
        shared_model: config.model.clone(),
        ..Default::default()
    };
    for json in [
        serde_json::json!({"modes":{"act":{"model":"one/act"}}}),
        serde_json::json!({"modes":{"plan":{"model":"two/plan"}}}),
        serde_json::json!({"modes":{"act":{"model":"three/act"}}}),
    ] {
        queue_session_switch(json, &queue, &mut chat, &config);
    }
    assert_eq!(chat.pending_model_picks.len(), 3);
    assert_eq!(chat.model, "three/act");
    assert_eq!(
        notice_texts(&chat).len(),
        3,
        "one transient notice per pick"
    );

    fold_applied(&mut chat, &config, "act", "one/act", Some("refused")).await;
    let overrides = chat.model_overrides.as_ref().expect("re-applied picks");
    assert_eq!(
        chat.pending_model_picks
            .iter()
            .map(|p| p.model.as_str())
            .collect::<Vec<_>>(),
        vec!["two/plan", "three/act"],
        "only the refused entry is dropped"
    );
    assert_eq!(
        notice_texts(&chat).len(),
        2,
        "the refused pick's notice leaves with it"
    );
    assert_eq!(
        overrides.get(ConfigMode::Plan),
        Some("two/plan"),
        "the later plan pick is re-applied over the restored snapshot"
    );
    assert_eq!(
        overrides.get(ConfigMode::Act),
        Some("three/act"),
        "the later act pick is re-applied too"
    );
    assert_eq!(chat.model, "three/act");

    fold_applied(&mut chat, &config, "plan", "two/plan", None).await;
    fold_applied(&mut chat, &config, "act", "three/act", None).await;
    assert!(chat.pending_model_picks.is_empty());
    assert!(
        notice_texts(&chat).is_empty(),
        "every notice left with its pick: {:?}",
        notice_texts(&chat)
    );
    assert_eq!(
        chat.model_overrides
            .as_ref()
            .and_then(|o| o.get(ConfigMode::Act)),
        Some("three/act")
    );
    assert_eq!(
        markers(&chat)
            .iter()
            .filter(|line| line.contains("failed"))
            .count(),
        1
    );
}

/// `/model` has no Shared scope: a Shared (or unknown) wire key never reaches
/// the display overrides, it is only reported.
#[test]
fn pick_outside_act_and_plan_is_reported_not_committed() {
    for key in ["shared", "team"] {
        let config = config();
        let mut chat = ChatView::default();
        commit_model_override(&mut chat, &config, key, "two/other", None);
        assert!(chat.model_overrides.is_none(), "{key} must not commit");
        let text = markers(&chat).join("\n");
        assert!(text.contains(&format!("`{key}`")), "{text}");
        assert!(text.contains("ignored"), "{text}");
        assert!(!text.contains("switched"), "{text}");
    }
}

/// Provider edits rebuild the client and belong to the idle `/model` path:
/// mid-turn they are refused BEFORE anything reaches the session queue.
#[tokio::test]
async fn provider_patch_while_running_is_refused_before_queueing() {
    let mut chat = ChatView::default();
    let queue = ModelSwitchQueue::default();

    queue_session_switch(
        serde_json::json!({"providers": {"deepseek": null}}),
        &queue,
        &mut chat,
        &config(),
    );

    assert_eq!(
        opencoder_session::pending_model_switches(&queue),
        0,
        "provider edits are never queued mid-turn"
    );
    assert!(chat.model_overrides.is_none());
    let text = markers(&chat).join("\n");
    assert!(text.contains("Provider changes apply when idle"), "{text}");
}

/// Only an Act/Plan patch carries a session pick: the top-level Shared
/// default (onboarding / `/config`) is not a `/model` selection.
#[tokio::test]
async fn patch_without_act_or_plan_model_is_refused() {
    for json in [
        serde_json::json!({"model": "openai/after"}),
        serde_json::json!({"modes": {"shared": {"model": "openai/shared"}}}),
        serde_json::json!({"fps": 10}),
    ] {
        let mut chat = ChatView::default();
        let queue = ModelSwitchQueue::default();
        queue_session_switch(json.clone(), &queue, &mut chat, &config());
        assert_eq!(
            opencoder_session::pending_model_switches(&queue),
            0,
            "{json} must not be queued"
        );
        assert!(chat.model_overrides.is_none());
        let text = markers(&chat).join("\n");
        assert!(text.contains("no model selection"), "{text}");
        assert!(!text.contains("queued \u{2192}"), "{text}");
    }
}

/// Several picks made during one long request keep their submission order;
/// the runner applies (and reports) them in that order. Each is committed as
/// it is queued, so the display already shows the last pick per mode and one
/// bookkeeping entry per pick waits for its verdict.
#[test]
fn queued_picks_keep_submission_order() {
    let mut chat = ChatView {
        agent: "act".into(),
        ..Default::default()
    };
    let queue = ModelSwitchQueue::default();
    let picks = [
        (
            serde_json::json!({"modes":{"plan":{"model":"openai/plan"}}}),
            ConfigMode::Plan,
            "openai/plan",
        ),
        (
            serde_json::json!({"modes":{"act":{"model":"openai/act"}}}),
            ConfigMode::Act,
            "openai/act",
        ),
        (
            serde_json::json!({"modes":{"plan":{"model":"openai/plan-2"}}}),
            ConfigMode::Plan,
            "openai/plan-2",
        ),
    ];
    for (json, _, _) in &picks {
        queue_session_switch(json.clone(), &queue, &mut chat, &config());
    }
    let expected: Vec<Option<(ConfigMode, String)>> = picks
        .iter()
        .map(|(_, mode, model)| Some((*mode, (*model).to_string())))
        .collect();
    assert_eq!(
        opencoder_session::pending_model_switches(&queue),
        expected.len(),
        "nothing is coalesced: the runner drains in order"
    );
    assert_eq!(
        opencoder_session::drain_round_boundaries(&queue)
            .into_iter()
            .map(|boundary| boundary.model_pick())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(opencoder_session::pending_model_switches(&queue), 0);
    assert!(
        markers(&chat).is_empty(),
        "queued picks create no transcript markers: {:?}",
        markers(&chat)
    );
    assert_eq!(
        notice_texts(&chat).len(),
        expected.len(),
        "one transient notice per pick"
    );
    assert_eq!(
        chat.pending_model_picks
            .iter()
            .map(|pick| pick.model.as_str())
            .collect::<Vec<_>>(),
        vec!["openai/plan", "openai/act", "openai/plan-2"],
        "bookkeeping keeps the same order"
    );
    let overrides = chat
        .model_overrides
        .as_ref()
        .expect("committed while queueing");
    assert_eq!(overrides.get(ConfigMode::Plan), Some("openai/plan-2"));
    assert_eq!(overrides.get(ConfigMode::Act), Some("openai/act"));
    assert_eq!(
        chat.model, "openai/act",
        "the Act chat shows the latest Act pick"
    );
}

/// `commit_session_switch` is also the direct display entry point (no queued
/// pick): it needs neither a client nor a worker channel, so the fold stays
/// side-effect free beyond the chat view itself.
#[test]
fn commit_display_matches_the_idle_switch_end_state() {
    let config = config();
    let mut chat = ChatView {
        agent: "act".into(),
        model: config.model.clone(),
        shared_model: config.model.clone(),
        ..Default::default()
    };
    commit_session_switch(
        &mut chat,
        &config,
        ConfigMode::Act,
        "openai/act-pick",
        Ok(()),
    );
    assert_eq!(
        chat.model_overrides
            .as_ref()
            .and_then(|o| o.get(ConfigMode::Act)),
        Some("openai/act-pick")
    );
    assert_eq!(chat.model, "openai/act-pick");
    assert_eq!(chat.shared_model, config.model, "Shared untouched");
    assert_eq!(
        markers(&chat),
        vec!["[/model] Act switched (session only) \u{2192} openai/act-pick".to_string()]
    );
}

/// The notices are render-time UI: `flatten_with` shows them below the
/// transcript (after every block), `flatten_for_copy` omits them entirely,
/// and both counts fall back once the receipts fold.
#[test]
fn pending_notices_render_below_the_transcript_and_never_enter_copy() {
    let config = config();
    let queue = ModelSwitchQueue::default();
    let mut chat = ChatView {
        agent: "act".into(),
        model: config.model.clone(),
        shared_model: config.model.clone(),
        ..Default::default()
    };
    let now = 1_000i64;
    let with_before = chat.flatten_with(0, now).len();
    let copy_before = chat.flatten_for_copy(0, now).len();

    queue_session_switch(
        serde_json::json!({"modes":{"act":{"model":"deepseek/deepseek-chat"}}}),
        &queue,
        &mut chat,
        &config,
    );
    chat.pending_config_notice = Some(ratatui::text::Line::from(
        "[/config] saved \u{2192} x (the next request uses it; the in-flight request finishes on the previous config)",
    ));
    let rendered = chat.flatten_with(0, now);
    assert_eq!(
        rendered.len(),
        with_before + 2,
        "exactly the two transient notices are added"
    );
    for line in &rendered[with_before..] {
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("the next request uses it"), "{text}");
    }
    assert_eq!(
        chat.flatten_for_copy(0, now).len(),
        copy_before,
        "copy mode never shows the notices"
    );
    assert_eq!(notice_texts(&chat).len(), 2);
    assert!(
        markers(&chat).is_empty(),
        "neither notice is a transcript marker: {:?}",
        markers(&chat)
    );

    // Receipts fold: verdict for the pick, applied reload for the save.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(fold_applied(
        &mut chat,
        &config,
        "act",
        "deepseek/deepseek-chat",
        None,
    ));
    chat.apply(&SessionEvent::ConfigReloadApplied { error: None });
    assert!(notice_texts(&chat).is_empty());
    assert_eq!(chat.flatten_with(0, now).len(), with_before);
    assert_eq!(chat.flatten_for_copy(0, now).len(), copy_before);
}

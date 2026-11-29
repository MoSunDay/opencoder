//! Display-title rendering tests extracted from the unified app_loop_tests
//! module to keep each file under the 800-line cap.

use super::*;

// ----- Regression: top title segments carry graded colors -----

/// Render a styled title `Line` to its plain text (span contents concatenated)
/// for textual assertions.
fn line_text(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// The provider prefix is omitted; workdir/model/effort carry the graded
/// palette (bold bright-blue workdir — the `thr` label colour — muted
/// separators, accent model, pink effort).
#[test]
fn compute_display_title_segments_carry_graded_colors() {
    use opencoder_core::Config;

    let chat = ChatView {
        agent: "act".to_string(),
        ..ChatView::default()
    };
    let config = Config {
        model: "bigmodel/glm-5.2".to_string(),
        reasoning_effort: Some("high".to_string()),
        ..Config::default()
    };

    let ds = compute_display(
        &chat,
        None,
        0,
        0,
        &config,
        Path::new("/root/opencoder"),
        80,
        crate::app::app_display::TOP_ARROW_W,
    );

    let t = line_text(&ds.display_title);
    assert_eq!(t, "/root/opencoder \u{00b7} glm-5.2 \u{00b7} high");
    assert!(
        !t.contains("bigmodel"),
        "provider prefix must not appear; got: {t}"
    );
    let spans = &ds.display_title.spans;
    assert_eq!(
        spans[0].style.fg,
        Some(crate::theme::status_label_color()),
        "workdir"
    );
    assert!(
        spans[0]
            .style
            .add_modifier
            .contains(ratatui::style::Modifier::BOLD),
        "workdir must be bold like the thr label"
    );
    assert_eq!(spans[1].style.fg, Some(crate::theme::muted()), "separator");
    assert_eq!(spans[2].style.fg, Some(crate::theme::accent()), "model");
    assert_eq!(spans[3].style.fg, Some(crate::theme::muted()), "separator");
    assert_eq!(spans[4].style.fg, Some(crate::theme::pink()), "effort");
    assert_eq!(
        ds.display_mode, "act",
        "top-level display_mode mirrors agent_name"
    );
}

/// A blank `reasoning_effort` is omitted without leaving a separator.
#[test]
fn compute_display_title_omits_blank_effort() {
    use opencoder_core::Config;

    let chat = ChatView {
        agent: "act".to_string(),
        ..ChatView::default()
    };
    let config = Config {
        model: "bigmodel/glm-5.2".to_string(),
        reasoning_effort: Some("   ".to_string()),
        ..Config::default()
    };

    let ds = compute_display(
        &chat,
        None,
        0,
        0,
        &config,
        Path::new("/root/opencoder"),
        80,
        crate::app::app_display::TOP_ARROW_W,
    );

    let t = line_text(&ds.display_title);
    assert_eq!(t, "/root/opencoder \u{00b7} glm-5.2");
    assert!(
        !t.ends_with("\u{00b7}"),
        "no trailing separator after the workdir; got: {t}"
    );
}

/// Subagent focus still swaps in the back/navigation title, unaffected by the
/// top-level title styling change.
#[test]
fn compute_display_subagent_title_keeps_navigation() {
    use opencoder_core::Config;

    let mut chat = ChatView::default();
    chat.blocks.push(crate::chat::ChatBlock::Subagent {
        id: "child-1".into(),
        child_session_id: "sub-s".into(),
        kind: "explore".into(),
        prompt: "investigate".into(),
        view: ChatView::default(),
        done: true,
        ok: true,
        cancelled: false,
        summary: String::new(),
        started_at_ms: 0,
        elapsed_ms: None,
    });

    let ds = compute_display(
        &chat,
        Some(0),
        0,
        0,
        &Config::default(),
        Path::new("/root/opencoder"),
        80,
        crate::app::app_display::TOP_ARROW_W,
    );

    let t = line_text(&ds.display_title);
    assert!(
        t.contains("[Ctrl+L] back"),
        "subagent view must keep its navigation title; got: {t}"
    );
    assert!(
        t.contains("investigate"),
        "subagent prompt stays in the navigation title; got: {t}"
    );
    assert_eq!(
        ds.display_mode, "explore",
        "subagent display_mode mirrors subagent kind"
    );
}

#[test]
fn remote_display_identifies_server_capability_instead_of_local_model() {
    let chat = ChatView {
        agent: "operator:ops".into(),
        remote: true,
        ..Default::default()
    };
    let ds = compute_display(
        &chat,
        None,
        0,
        0,
        &opencoder_core::Config::default(),
        Path::new("/local"),
        80,
        crate::app::app_display::TOP_ARROW_W,
    );
    assert_eq!(line_text(&ds.display_title), "Server · operator:ops");
    assert_eq!(ds.display_mode, "operator:ops");
}

/// The title mirrors the LIVE session's model (`chat.model`, kept in sync by
/// ModelSwitch events / session switches) — the outer run config's model is
/// only the fallback when the live value is unknown. Before the fix the
/// title always showed the outer config model, so switching models (or
/// resuming a session with a different persisted model) displayed a name
/// that did not match the model actually answering.
#[test]
fn compute_display_title_prefers_live_session_model_over_config() {
    use opencoder_core::Config;

    let chat = ChatView {
        agent: "act".to_string(),
        model: "bigmodel/gpt-9".to_string(),
        ..ChatView::default()
    };
    let config = Config {
        model: "bigmodel/glm-5.2".to_string(),
        ..Config::default()
    };

    let ds = compute_display(
        &chat,
        None,
        0,
        0,
        &config,
        Path::new("/root/opencoder"),
        80,
        crate::app::app_display::TOP_ARROW_W,
    );

    let t = line_text(&ds.display_title);
    assert!(
        t.contains("gpt-9"),
        "live session model must win in the title; got: {t}"
    );
    assert!(
        !t.contains("glm-5.2"),
        "outer config model must not leak into the title; got: {t}"
    );
}

/// Mid-turn (`running`) saves commit the display when they are queued, not
/// when the runner's verdict comes back: a `/model` Enter → `n` Act pick and
/// a `/config` Act Save (effort → high) both change what the NEXT LLM request
/// uses, so the title — computed from `chat` plus the outer config — must show
/// the new model / effort at once. It used to lag one LLM round behind the
/// runtime (it only moved on `ModelOverrideApplied` / the turn-boundary
/// reload).
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn compute_display_title_shows_midturn_model_pick_and_config_save_at_once() {
    use super::config_busy_gate_tests::{config, press};
    use crate::model_menu::reasoning::Reasoning;
    use crate::model_menu::{
        ModeConfigForm, ModeField, ModeMenuKind, ModeSelection, ModelMenu, ProviderList,
    };
    use crate::worker::UiCmd;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use opencoder_session::ModelSwitchQueue;

    let _guard = super::HOME_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _isolation = opencoder_core::scoped_config_home(tmp.path().join("home"));
    let workdir = tmp.path().join("project");
    std::fs::create_dir_all(&workdir).unwrap();
    std::fs::write(
        workdir.join("opencoder.json"),
        serde_json::to_string(&config()).unwrap(),
    )
    .unwrap();
    let queue = ModelSwitchQueue::default();
    let title = |chat: &ChatView, config: &opencoder_core::Config| {
        line_text(
            &compute_display(
                chat,
                None,
                0,
                0,
                config,
                Path::new("/root/opencoder"),
                80,
                crate::app::app_display::TOP_ARROW_W,
            )
            .display_title,
        )
    };

    // Running `/model`: Enter arms the session-only prompt, `n` picks Act.
    let (flow, menu, _, chat, _, command) = press(
        true,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        Some(ModelMenu::List(ProviderList::new(&config()))),
        ChatView {
            agent: "act".into(),
            ..Default::default()
        },
        &workdir,
        false,
        &queue,
    )
    .await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(command.is_none());
    let (flow, _, outer, chat, _, command) = press(
        true,
        KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
        menu,
        chat,
        &workdir,
        false,
        &queue,
    )
    .await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(command.is_none(), "{command:?}");
    assert_eq!(
        title(&chat, &outer),
        "/root/opencoder \u{00b7} deepseek-chat",
        "the title shows the queued Act pick before any runner verdict"
    );

    // Running `/config`: the Act form saves effort = high.
    let selection = ModeSelection::new(
        opencoder_core::Config::load(&workdir).unwrap(),
        opencoder_core::ConfigMode::Act,
        ModeMenuKind::Config,
        &workdir,
        None,
    );
    let mut form = ModeConfigForm::new(selection, opencoder_core::ConfigMode::Act);
    form.reasoning_inherit = false;
    form.reasoning = Reasoning::High;
    form.focus = ModeField::Save;
    let (flow, menu, outer, chat, _, command) = press(
        true,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        Some(ModelMenu::ModeConfig(form)),
        chat,
        &workdir,
        false,
        &queue,
    )
    .await;
    assert!(matches!(flow, LoopFlow::Proceed));
    assert!(menu.is_none(), "the saved form closes");
    assert!(
        matches!(&command, Some(UiCmd::ReloadConfig { ack: None, .. })),
        "only the turn-boundary reconcile reaches the worker: {command:?}"
    );
    assert_eq!(
        title(&chat, &outer),
        "/root/opencoder \u{00b7} deepseek-chat \u{00b7} high",
        "the title shows the saved effort before the runner applies it"
    );
    // The bookkeeping entry of the pick is still pending (no verdict yet);
    // the display is not waiting on it.
    assert_eq!(chat.pending_model_picks.len(), 1);
}

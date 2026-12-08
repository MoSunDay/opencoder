//! Shared test helpers and cross-cutting tests (mask_key, Reasoning cycle).

use crate::model_menu::state::mask_key;
use crate::model_menu::Reasoning;
use crossterm::event::{KeyCode, KeyModifiers};
use opencoder_core::Config;

pub(crate) fn cfg() -> Config {
    Config {
        model: "openai/gpt-4o-mini".to_string(),
        provider: opencoder_core::ProviderConfig {
            temperature: None,
            protocol: "chat_completions".into(),
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: Some("sk-abcd1234567".to_string()),
            model: None,
            headers: Vec::new(),
        },
        reasoning_effort: Some("high".to_string()),
        compaction: opencoder_core::CompactionConfig {
            context_threshold: 80_000,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A config with one custom provider named "deepseek" that is the active model.
pub(crate) fn provider_cfg() -> Config {
    let mut c = cfg();
    c.model = "deepseek/deepseek-chat".to_string();
    c.providers.insert(
        "deepseek".to_string(),
        opencoder_core::ProviderConfig {
            temperature: None,
            protocol: "chat_completions".into(),
            base_url: "https://api.deepseek.com/v1".to_string(),
            api_key: Some("dk-secret-key".to_string()),
            model: Some("deepseek-chat".to_string()),
            headers: vec![opencoder_core::HttpHeader {
                name: "X-Region".into(),
                value: "eu".into(),
            }],
        },
    );
    c
}

pub(crate) fn key(c: char) -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty())
}
pub(crate) fn enter() -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::empty())
}
pub(crate) fn left() -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(KeyCode::Left, KeyModifiers::empty())
}
pub(crate) fn right() -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(KeyCode::Right, KeyModifiers::empty())
}
pub(crate) fn esc() -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(KeyCode::Esc, KeyModifiers::empty())
}
pub(crate) fn backspace() -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(KeyCode::Backspace, KeyModifiers::empty())
}
/// Ctrl+<c> chord (the char form terminals report for Ctrl+L / Ctrl+U).
pub(crate) fn ctrl(c: char) -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

// ── HOME isolation ─────────────────────────────────────────────────────────
//
// `Config::save_target` is repo-scoped (`project_config_paths(working_dir)`),
// but `Config::load` still merges the global files `~/.opencoder/config.json` /
// `~/.opencoder/opencoder.json` and the XDG `~/.config/opencoder/config.json`,
// and the Env marker / Env directories resolve under the real `HOME`. A test
// that passes a tempdir as `working_dir` but leaves the real `HOME` /
// `XDG_CONFIG_HOME` in place reads (and an Env-aware write then overwrites)
// the *real* global config (observed: `model` clobbered to a test value).
//
// `lock_home` installs a *thread-local* config-home override (no process-env
// mutation) so every global candidate resolves inside the tempdir and the real
// user config is untouched. Thread-local isolation also disables env overlays
// (OPENCODER_MODEL etc.) on this thread, and — being per-thread — needs no
// process-wide mutex: there is no `std::env::set_var` for a concurrent reader
// to race, so the classic 0-vs-406 sys_tokens flake cannot occur.
pub(crate) fn lock_home(home: &std::path::Path) -> opencoder_core::ScopedConfigHome {
    opencoder_core::scoped_config_home(home.to_path_buf())
}

/// Run one typed `/env` command through the manager as its pending command
/// (the first keystroke executes it).
pub(crate) fn execute_env_command(
    workdir: &std::path::Path,
    command: crate::command::EnvCommand,
) -> (
    crate::model_menu::ModelOutcome,
    Option<crate::model_menu::ModelMenu>,
) {
    crate::model_menu::env::handle_key(
        crate::model_menu::EnvMenu::with_command(workdir, command),
        crossterm::event::KeyEvent::new(KeyCode::Null, KeyModifiers::NONE),
    )
}

/// Seed `<home>/.opencoder/envs/<name>/config.json` with `value`.
pub(crate) fn write_env_config(home: &std::path::Path, name: &str, value: serde_json::Value) {
    std::fs::create_dir_all(home.join(".opencoder/envs").join(name)).unwrap();
    std::fs::write(
        home.join(".opencoder/envs").join(name).join("config.json"),
        value.to_string(),
    )
    .unwrap();
}

// ── mask_key ──────────────────────────────────────────────────────────────

#[test]
fn mask_hides_short_keys_entirely() {
    assert_eq!(mask_key(""), "(unset)");
    assert_eq!(mask_key("abc"), "****");
    assert_eq!(mask_key("sk-abcd1234567"), "sk****4567");
}

// ── Reasoning ─────────────────────────────────────────────────────────────

#[test]
fn reasoning_cycle_is_circular() {
    let mut r = Reasoning::Off;
    let seq = [
        Reasoning::None,
        Reasoning::Minimal,
        Reasoning::Low,
        Reasoning::Medium,
        Reasoning::High,
        Reasoning::XHigh,
        Reasoning::Max,
        Reasoning::Off,
    ];
    for expect in seq {
        r = r.next();
        assert_eq!(r, expect);
    }
}

#[test]
fn reasoning_new_levels_round_trip() {
    // from_config parses the extended effort values xhigh / max.
    assert_eq!(Reasoning::from_config(Some("xhigh")), Reasoning::XHigh);
    assert_eq!(Reasoning::from_config(Some("max")), Reasoning::Max);
    // case-insensitive + trimmed, like the other levels.
    assert_eq!(Reasoning::from_config(Some("  XHigh ")), Reasoning::XHigh);
    // Unknown effort values are retained so opening the form cannot erase them.
    assert_eq!(
        Reasoning::from_config(Some("ultra")),
        Reasoning::Custom("ultra".into())
    );

    // to_option emits the literal provider tokens.
    assert_eq!(Reasoning::XHigh.to_option().as_deref(), Some("xhigh"));
    assert_eq!(Reasoning::Max.to_option().as_deref(), Some("max"));
    assert_eq!(Reasoning::Off.to_option(), None);

    // Full parse -> serialize round-trip for the whole scale.
    for variant in [
        Reasoning::Off,
        Reasoning::None,
        Reasoning::Minimal,
        Reasoning::Low,
        Reasoning::Medium,
        Reasoning::High,
        Reasoning::XHigh,
        Reasoning::Max,
    ] {
        let s = variant.to_option();
        assert_eq!(Reasoning::from_config(s.as_deref()), variant);
    }

    // prev inverts next across the new variants.
    assert_eq!(Reasoning::XHigh.prev(), Reasoning::High);
    assert_eq!(Reasoning::Max.prev(), Reasoning::XHigh);
    assert_eq!(Reasoning::High.next(), Reasoning::XHigh);
    assert_eq!(Reasoning::XHigh.next(), Reasoning::Max);
}

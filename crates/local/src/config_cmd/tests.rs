use std::path::Path;

use clap::Parser;
use opencoder_core::{
    config_env_status, config_env_status_for, create_config_env, scoped_config_home, Config,
    ConfigEnvSource,
};
use serde_json::Value;

use super::{config_env_apply, config_show_json, models_summary};
use crate::{Cli, Command};

fn read_json(path: &Path) -> Value {
    let raw =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&raw).unwrap()
}

/// Parse the CLI with `--workdir` and run `config_dispatch` on the `config`
/// subcommand; the subcommand must succeed.
async fn dispatch_config(workdir: &Path, args: &[&str]) {
    let mut argv = vec![
        "opencoder".to_string(),
        "--workdir".to_string(),
        workdir.to_str().unwrap().to_string(),
    ];
    argv.extend(args.iter().map(|a| a.to_string()));
    let cli = Cli::parse_from(argv);
    match &cli.command {
        Some(Command::Config { sub }) => super::config_dispatch(&cli, sub)
            .await
            .unwrap_or_else(|e| panic!("config dispatch must succeed: {e:#}")),
        other => panic!("expected Config command, got {other:?}"),
    }
}

fn repo_config(workdir: &Path) -> std::path::PathBuf {
    workdir.join(".opencoder").join("config.json")
}

// -- `config set` --------------------------------------------------------

/// The default route is the repo scope: the pre-existing project file with
/// editable keys is updated and the global config is never written.
#[tokio::test]
async fn config_set_persists_model_to_disk() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    // Isolate config discovery + the global home (thread-local, so parallel
    // tests are unaffected): the repo route must never touch `~/.opencoder`.
    let _guard = scoped_config_home(home.path().to_path_buf());
    let workdir = work.path();
    std::fs::write(workdir.join("opencoder.json"), r#"{"model":"old-model"}"#).unwrap();

    dispatch_config(workdir, &["config", "set", "openai/gpt-4o"]).await;

    assert_eq!(
        read_json(&workdir.join("opencoder.json"))["model"],
        "openai/gpt-4o"
    );
    let global = home.path().join(".opencoder/config.json");
    assert!(
        !global.exists(),
        "the default route must not write the global config"
    );
}

/// `--global` is the explicit opt-out: only the global config is written and
/// nothing appears under the workdir.
#[tokio::test]
async fn config_set_global_writes_global_config_only() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let workdir = work.path();

    dispatch_config(workdir, &["config", "set", "openai/gpt-4o", "--global"]).await;

    let global = home.path().join(".opencoder/config.json");
    assert_eq!(read_json(&global)["model"], "openai/gpt-4o");
    let created: Vec<_> = std::fs::read_dir(workdir).unwrap().collect();
    assert!(created.is_empty(), "workdir must stay untouched");
    assert_eq!(Config::load(workdir).unwrap().model, "openai/gpt-4o");
}

// -- `config env` --------------------------------------------------------

/// The full lifecycle: a repo selection, then a global one (the repo still
/// wins), then clearing each; the report text mirrors every step.
#[test]
fn config_env_selects_repo_then_global_then_clear() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let workdir = work.path();
    create_config_env("alpha").unwrap();
    create_config_env("beta").unwrap();
    let repo_file = repo_config(workdir);

    // Repo selection: written to the repo config and effective immediately.
    let out = config_env_apply(workdir, Some("alpha"), false, false).unwrap();
    assert_eq!(read_json(&repo_file)["project"]["env"], "alpha");
    let status = config_env_status_for(workdir).unwrap();
    assert_eq!(status.active.as_deref(), Some("alpha"));
    assert_eq!(status.repo_env.as_deref(), Some("alpha"));
    assert_eq!(status.source, ConfigEnvSource::Repo);
    assert_eq!(
        out.text,
        format!(
            "repo Env \u{2192} alpha\nsaved \u{2192} {}",
            repo_file.display()
        )
    );
    assert!(out.warning.is_none(), "{:?}", out.warning);

    // Global selection: the marker moves, the repo selection still wins.
    let out = config_env_apply(workdir, Some("beta"), false, true).unwrap();
    assert_eq!(out.text, "global Env \u{2192} beta");
    assert_eq!(config_env_status().unwrap().active.as_deref(), Some("beta"));
    let status = config_env_status_for(workdir).unwrap();
    assert_eq!(status.repo_env.as_deref(), Some("alpha"));
    assert_eq!(status.global_env.as_deref(), Some("beta"));
    assert_eq!(status.active.as_deref(), Some("alpha"));

    // Status: repo, global and effective lines.
    let out = config_env_apply(workdir, None, false, false).unwrap();
    assert_eq!(
        out.text,
        "repo Env: alpha\nglobal Env: beta\neffective Env: alpha"
    );

    // Clearing the repo selection: the marker applies again.
    let out = config_env_apply(workdir, None, true, false).unwrap();
    assert_eq!(
        out.text,
        format!(
            "repo Env \u{2192} none (unset; the global marker applies again)\nrepo config \u{2192} {}",
            repo_file.display()
        )
    );
    assert!(read_json(&repo_file)["project"].get("env").is_none());
    let status = config_env_status_for(workdir).unwrap();
    assert_eq!(status.active.as_deref(), Some("beta"));
    assert_eq!(status.source, ConfigEnvSource::Global);

    // Clearing the marker: nothing is selected anywhere.
    let out = config_env_apply(workdir, None, true, true).unwrap();
    assert_eq!(out.text, "global Env \u{2192} none");
    assert_eq!(config_env_status().unwrap().active, None);
    assert!(!home.path().join(".opencoder/active_env").exists());
    let out = config_env_apply(workdir, None, false, false).unwrap();
    assert_eq!(
        out.text,
        "repo Env: none\nglobal Env: none\neffective Env: none"
    );
}

/// `config env <name>` through the CLI dispatch pins the repo selection and
/// leaves the global marker alone.
#[tokio::test]
async fn config_env_subcommand_pins_the_repo_selection() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let workdir = work.path();
    create_config_env("alpha").unwrap();

    dispatch_config(workdir, &["config", "env", "alpha"]).await;

    assert_eq!(read_json(&repo_config(workdir))["project"]["env"], "alpha");
    assert_eq!(
        config_env_status_for(workdir).unwrap().active.as_deref(),
        Some("alpha")
    );
    assert!(
        config_env_status().unwrap().active.is_none(),
        "the global marker must stay untouched"
    );
}

/// A valid name that names no Env yet is still saved (the Env may be created
/// later): the command succeeds and carries a warning instead; the status
/// view fails closed on that selection, after printing the global line.
#[test]
fn config_env_selecting_a_missing_env_saves_and_warns() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let workdir = work.path();
    let repo_file = repo_config(workdir);

    let out = config_env_apply(workdir, Some("ghost"), false, false).unwrap();
    assert_eq!(
        out.text,
        format!(
            "repo Env \u{2192} ghost\nsaved \u{2192} {}",
            repo_file.display()
        )
    );
    assert_eq!(read_json(&repo_file)["project"]["env"], "ghost");
    let warning = out.warning.expect("a missing Env must be reported");
    assert!(warning.starts_with("warning: "), "{warning}");
    assert!(warning.contains("ghost"), "{warning}");

    let err = config_env_apply(workdir, None, false, false).unwrap_err();
    let chain = format!("{err:#}");
    assert!(chain.contains("repo Env selection is invalid"), "{chain}");
    assert!(chain.contains("ghost"), "{chain}");

    // An invalid name is rejected before anything is written.
    let before = std::fs::read(&repo_file).unwrap();
    assert!(
        config_env_apply(workdir, Some("bad name"), false, false).is_err(),
        "an invalid Env name must be refused"
    );
    assert_eq!(std::fs::read(&repo_file).unwrap(), before);
}

/// A marker naming no real Env is reported as stale and ignored.
#[test]
fn config_env_status_notes_a_stale_global_marker() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let marker = home.path().join(".opencoder/active_env");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, "gone\n").unwrap();

    let out = config_env_apply(work.path(), None, false, false).unwrap();
    assert_eq!(
        out.text,
        "repo Env: none\nglobal Env: gone\neffective Env: none\nnote: global marker is stale and ignored"
    );
}

// -- `config show` / `models` rendering -----------------------------------

#[test]
fn config_show_json_masks_api_keys() {
    use std::collections::HashMap;

    let mut providers = HashMap::new();
    providers.insert(
        "zhipuai".to_string(),
        opencoder_core::ProviderConfig {
            temperature: None,
            protocol: "chat_completions".into(),
            base_url: "https://api.example/v1".to_string(),
            api_key: Some("sk-test-1234567890abcdef".to_string()),
            model: None,
            headers: Vec::new(),
        },
    );
    providers.insert(
        "short".to_string(),
        opencoder_core::ProviderConfig {
            temperature: None,
            protocol: "chat_completions".into(),
            base_url: "https://api.example/v1".to_string(),
            api_key: Some("abcd".to_string()),
            model: None,
            headers: Vec::new(),
        },
    );
    let cfg = Config {
        providers,
        ..Config::default()
    };
    let out = config_show_json(&cfg).unwrap();
    assert!(
        out.contains("\"sk-t***\""),
        "long key must be masked to first 4 chars + ***:\n{out}"
    );
    assert!(
        out.contains("\"***\""),
        "short key (<=4 chars) must be fully masked:\n{out}"
    );
    assert!(
        !out.contains("sk-test-1234567890abcdef"),
        "full api_key values must never appear:\n{out}"
    );
}

#[test]
fn models_summary_shows_reasoning_effort_when_set() {
    let cfg = Config {
        reasoning_effort: Some("medium".into()),
        ..Default::default()
    };
    let s = models_summary(&cfg);
    assert!(
        s.contains("thinking     : medium  (reasoning_effort)"),
        "reasoning_effort line must appear, got:\n{s}"
    );
}

#[test]
fn models_summary_shows_unset_when_absent() {
    let cfg = Config::default();
    let s = models_summary(&cfg);
    assert!(
        s.contains("thinking     : <unset, provider default>"),
        "absent reasoning_effort must render unset marker, got:\n{s}"
    );
}

#[test]
fn models_summary_shows_interleave_on_by_default() {
    let cfg = Config::default();
    let s = models_summary(&cfg);
    assert!(
        s.contains("interleave   : on  (reasoning_content round-trip on tool turns)"),
        "default interleaved_thinking must render on, got:\n{s}"
    );
}

#[test]
fn models_summary_shows_interleave_off() {
    let cfg = Config {
        interleaved_thinking: Some(false),
        ..Default::default()
    };
    let s = models_summary(&cfg);
    assert!(
        s.contains("interleave   : off"),
        "interleaved_thinking=false must render off, got:\n{s}"
    );
}

#[test]
fn models_summary_lists_named_providers() {
    use opencoder_core::ProviderConfig;
    use std::collections::HashMap;

    let mut providers = HashMap::new();
    providers.insert(
        "deepseek".to_string(),
        ProviderConfig {
            temperature: None,
            protocol: "chat_completions".into(),
            base_url: "https://api.deepseek.com/v1".to_string(),
            api_key: Some("sk-dk".to_string()),
            model: Some("deepseek-chat".to_string()),
            headers: Vec::new(),
        },
    );
    providers.insert(
        "openai".to_string(),
        ProviderConfig {
            temperature: None,
            protocol: "chat_completions".into(),
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: None,
            model: Some("gpt-4o".to_string()),
            headers: Vec::new(),
        },
    );
    let cfg = Config {
        model: "deepseek/deepseek-chat".to_string(),
        providers,
        ..Default::default()
    };
    let s = models_summary(&cfg);
    // Both providers listed with their base_url and model.
    assert!(
        s.contains("provider *   : deepseek | https://api.deepseek.com/v1 | deepseek-chat"),
        "active provider (deepseek) must be marked with *, got:\n{s}"
    );
    assert!(
        s.contains("provider     : openai | https://api.openai.com/v1 | gpt-4o"),
        "inactive provider (openai) must be listed without marker, got:\n{s}"
    );
}

#[test]
fn models_summary_shows_none_when_no_providers() {
    let cfg = Config::default();
    let s = models_summary(&cfg);
    assert!(
        s.contains("providers    : <none configured"),
        "empty providers must show the 'none configured' line, got:\n{s}"
    );
}

#[test]
fn models_summary_renders_multimodal_and_ultra_states() {
    let default_s = models_summary(&Config::default());
    assert!(
        default_s.contains("multimodal   : <unset, defaults off>"),
        "{default_s}"
    );
    assert!(
        default_s.contains("ultra        : <unset, defaults off>"),
        "{default_s}"
    );

    let on_cfg = Config {
        multimodal: Some(true),
        ultra: Some(true),
        ..Default::default()
    };
    let on_s = models_summary(&on_cfg);
    assert!(on_s.contains("multimodal   : on"), "{on_s}");
    assert!(on_s.contains("ultra        : on"), "{on_s}");
}

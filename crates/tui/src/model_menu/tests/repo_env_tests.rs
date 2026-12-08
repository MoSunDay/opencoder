//! Repo-level Env selection (`/env <name>`, `/env off`) versus the global
//! marker (`/env global ...`): what each command writes, what the menu
//! shows and how an invalid selection recovers.

use std::path::{Path, PathBuf};

use crate::command::EnvCommand;
use crate::model_menu::{
    render_model_popup, EnvMenu, ModeMenuKind, ModeSelection, ModelMenu, ModelOutcome,
};
use opencoder_core::{
    activate_config_env, config_env_status, config_env_status_for, create_config_env,
    set_repo_config_env, Config, ConfigEnvSource, ConfigMode, ConfigSaveRoute, ScopedConfigHome,
};
use ratatui::{backend::TestBackend, Terminal};
use serde_json::{json, Value};

use super::common::{execute_env_command, write_env_config};

/// A git repository at `<root>/repo` (`.git` directory) whose workdir is the
/// empty sub-directory `<root>/repo/sub`; the config home is isolated under
/// `<root>/home`, outside the repository. Returns `(guard, home, repo, workdir)`.
fn repo_fixture(root: &Path) -> (ScopedConfigHome, PathBuf, PathBuf, PathBuf) {
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let workdir = repo.join("sub");
    std::fs::create_dir_all(&workdir).unwrap();
    let home = root.join("home");
    let guard = opencoder_core::scoped_config_home(home.clone());
    (guard, home, repo, workdir)
}

/// Create `name` with a distinct `model`, so a loaded config proves which
/// Env applied.
fn create_env(home: &Path, name: &str) {
    create_config_env(name).unwrap();
    write_env_config(home, name, json!({"model": format!("openai/{name}-model")}));
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn repo_env_of(repo: &Path) -> Option<String> {
    read_json(&repo.join(".opencoder/config.json"))["project"]["env"]
        .as_str()
        .map(str::to_owned)
}

fn reload_of(outcome: ModelOutcome) -> (Config, String) {
    match outcome {
        ModelOutcome::ReloadEnv(config, label) => (*config, label),
        _ => panic!("expected a runtime reload"),
    }
}

/// Select `name` for the repo through the menu; the activation must reload.
fn activate_repo(workdir: &Path, name: &str) {
    let (outcome, next) = execute_env_command(workdir, EnvCommand::Activate(name.into()));
    let (_, label) = reload_of(outcome);
    assert!(next.is_none());
    assert_eq!(label, format!("activated Env `{name}` (repo)"));
}

fn popup_text(menu: &ModelMenu) -> String {
    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            render_model_popup(frame, area, 22, menu);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..24)
        .map(|y| {
            (0..100)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn repo_activation_writes_project_env_and_overrides_global_marker() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, home, repo, workdir) = repo_fixture(root.path());
    create_env(&home, "alpha");
    create_env(&home, "beta");
    activate_config_env("beta").unwrap();

    let (outcome, next) = execute_env_command(&workdir, EnvCommand::Activate("alpha".into()));
    let (config, label) = reload_of(outcome);
    assert!(next.is_none());
    assert_eq!(label, "activated Env `alpha` (repo)");
    assert_eq!(
        config.model, "openai/alpha-model",
        "the repo selection wins"
    );

    assert_eq!(repo_env_of(&repo).as_deref(), Some("alpha"));
    assert_eq!(
        std::fs::read_dir(&workdir).unwrap().count(),
        0,
        "nothing is written under the sub-directory"
    );

    let status = config_env_status_for(&workdir).unwrap();
    assert_eq!(status.active.as_deref(), Some("alpha"));
    assert_eq!(status.source, ConfigEnvSource::Repo);
    assert_eq!(status.global_env.as_deref(), Some("beta"));
    assert_eq!(
        config_env_status().unwrap().active.as_deref(),
        Some("beta"),
        "the marker-only view is untouched"
    );

    let menu = EnvMenu::new(&workdir);
    assert_eq!(menu.repo_env.as_deref(), Some("alpha"));
    assert_eq!(menu.global_env.as_deref(), Some("beta"));
    assert_eq!(menu.effective_env.as_deref(), Some("alpha"));
    let position = |name: &str| {
        menu.entries
            .iter()
            .position(|env| env.name == name)
            .unwrap()
    };
    assert!(
        menu.entries[position("alpha")].active,
        "the row marker is the effective Env"
    );
    assert!(!menu.entries[position("beta")].active);
    assert_eq!(
        menu.selected,
        position("alpha"),
        "selection defaults to the effective Env"
    );
}

/// `/env off` (repo) is a clear, not an explicit off: the marker applies
/// again, and with nothing to clear no project file is even created.
#[test]
fn repo_off_clears_the_selection_so_the_marker_applies_again() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, home, repo, workdir) = repo_fixture(root.path());
    create_env(&home, "alpha");
    activate_config_env("alpha").unwrap();

    let (outcome, next) = execute_env_command(&workdir, EnvCommand::Deactivate);
    let (config, label) = reload_of(outcome);
    assert!(next.is_none());
    assert_eq!(
        label,
        "cleared the repo Env selection (the global marker applies again)"
    );
    assert_eq!(config.model, "openai/alpha-model");
    assert!(
        !repo.join(".opencoder").exists(),
        "clearing without a selection writes no project file"
    );
    let status = config_env_status_for(&workdir).unwrap();
    assert_eq!(status.active.as_deref(), Some("alpha"));
    assert_eq!(status.source, ConfigEnvSource::Global);
    assert_eq!(status.repo_env, None);
    assert_eq!(status.global_env.as_deref(), Some("alpha"));

    // With a repo selection the key is removed and the marker wins again.
    create_env(&home, "beta");
    set_repo_config_env(&workdir, "beta").unwrap();
    assert_eq!(
        config_env_status_for(&workdir).unwrap().active.as_deref(),
        Some("beta")
    );
    let (outcome, _) = execute_env_command(&workdir, EnvCommand::Deactivate);
    let (config, _) = reload_of(outcome);
    assert_eq!(config.model, "openai/alpha-model");
    assert_eq!(repo_env_of(&repo), None);
    let status = config_env_status_for(&workdir).unwrap();
    assert_eq!(status.source, ConfigEnvSource::Global);
    assert_eq!(
        config_env_status().unwrap().active.as_deref(),
        Some("alpha"),
        "the marker-only view is untouched"
    );
}

#[test]
fn global_subcommands_edit_marker_not_repo() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, home, repo, workdir) = repo_fixture(root.path());
    create_env(&home, "alpha");

    let (outcome, _) = execute_env_command(&workdir, EnvCommand::ActivateGlobal("alpha".into()));
    let (config, label) = reload_of(outcome);
    assert_eq!(label, "activated global Env `alpha`");
    assert_eq!(config.model, "openai/alpha-model");
    let status = config_env_status_for(&workdir).unwrap();
    assert_eq!(status.active.as_deref(), Some("alpha"));
    assert_eq!(status.source, ConfigEnvSource::Global);
    assert_eq!(status.repo_env, None);
    assert!(
        !repo.join(".opencoder").exists(),
        "the global sub-command never writes the repo config"
    );

    let (outcome, _) = execute_env_command(&workdir, EnvCommand::DeactivateGlobal);
    let (config, label) = reload_of(outcome);
    assert_eq!(label, "deactivated the global Env");
    assert_eq!(config.model, Config::default().model);
    assert_eq!(config_env_status().unwrap().active, None);

    // Deleting the marker-selected Env: core clears the marker itself.
    execute_env_command(&workdir, EnvCommand::ActivateGlobal("alpha".into()));
    let (outcome, next) = execute_env_command(&workdir, EnvCommand::Delete("alpha".into()));
    let (_, label) = reload_of(outcome);
    assert!(next.is_none());
    assert_eq!(label, "deleted active Env `alpha`");
    assert!(!home.join(".opencoder/envs/alpha").exists());
    assert_eq!(config_env_status().unwrap().active, None);
}

#[test]
fn repo_selection_of_missing_env_shows_error_and_off_recovers() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, _home, _repo, workdir) = repo_fixture(root.path());
    set_repo_config_env(&workdir, "ghost").unwrap();

    let menu = EnvMenu::new(&workdir);
    assert!(
        menu.error
            .as_deref()
            .is_some_and(|error| error.contains("ghost")),
        "{:?}",
        menu.error
    );
    assert_eq!(menu.repo_env, None);
    assert_eq!(menu.global_env, None);
    assert_eq!(menu.effective_env, None);
    assert!(!menu.stale_marker);

    let (outcome, next) = execute_env_command(&workdir, EnvCommand::Deactivate);
    let (_, label) = reload_of(outcome);
    assert!(next.is_none());
    assert_eq!(
        label,
        "cleared the repo Env selection (the global marker applies again)"
    );
    assert_eq!(config_env_status_for(&workdir).unwrap().active, None);
}

#[test]
fn activating_a_missing_env_is_rejected_and_keeps_the_previous_selection() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, home, repo, workdir) = repo_fixture(root.path());
    create_env(&home, "alpha");
    activate_repo(&workdir, "alpha");

    let (outcome, next) = execute_env_command(&workdir, EnvCommand::Activate("ghost".into()));
    assert!(matches!(outcome, ModelOutcome::Idle));
    let Some(ModelMenu::Env(menu)) = next else {
        panic!("a rejected activation keeps the manager open")
    };
    assert!(menu
        .error
        .as_deref()
        .is_some_and(|error| error.contains("ghost")));
    assert_eq!(menu.repo_env.as_deref(), Some("alpha"));
    assert_eq!(menu.effective_env.as_deref(), Some("alpha"));
    assert_eq!(repo_env_of(&repo).as_deref(), Some("alpha"));
    assert_eq!(
        config_env_status_for(&workdir).unwrap().active.as_deref(),
        Some("alpha")
    );
}

#[test]
fn deleting_repo_selected_env_clears_selection_before_reload() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, home, repo, workdir) = repo_fixture(root.path());
    create_env(&home, "alpha");
    activate_repo(&workdir, "alpha");

    let (outcome, next) = execute_env_command(&workdir, EnvCommand::Delete("alpha".into()));
    let (config, label) = reload_of(outcome);
    assert!(next.is_none());
    assert_eq!(label, "deleted active Env `alpha`");
    assert_eq!(config.model, Config::default().model);
    assert!(!home.join(".opencoder/envs/alpha").exists());
    assert_eq!(repo_env_of(&repo), None, "project.env must not dangle");
    assert_eq!(config_env_status_for(&workdir).unwrap().active, None);
}

#[test]
fn save_target_views_prefer_the_repo_selection_over_the_global_marker() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, home, _repo, workdir) = repo_fixture(root.path());
    create_env(&home, "alpha");
    create_env(&home, "beta");
    activate_config_env("beta").unwrap();
    activate_repo(&workdir, "alpha");

    let model = ModeSelection::new(
        Config::default(),
        ConfigMode::Act,
        ModeMenuKind::Model,
        &workdir,
        None,
    );
    assert_eq!(model.save_target.active_env.as_deref(), Some("alpha"));
    assert_eq!(model.save_target.route, ConfigSaveRoute::ActiveEnv);
    assert_eq!(model.save_target.env_label(), "alpha");
    assert_eq!(
        model.save_target.path,
        home.join(".opencoder/envs/alpha/config.json")
            .display()
            .to_string()
    );

    // An invalid repo selection fails closed: no Env is reported, and the
    // route falls back to the repo target instead of the marker Env.
    set_repo_config_env(&workdir, "ghost").unwrap();
    let invalid = ModeSelection::new(
        Config::default(),
        ConfigMode::Act,
        ModeMenuKind::Model,
        &workdir,
        None,
    );
    assert_eq!(invalid.save_target.active_env, None);
    assert_eq!(invalid.save_target.env_label(), "none");
    assert!(
        invalid.save_target.path.starts_with("unavailable:"),
        "{}",
        invalid.save_target.path
    );
}

#[test]
fn env_popup_shows_repo_global_and_effective_envs() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, home, _repo, workdir) = repo_fixture(root.path());
    create_env(&home, "alpha");
    create_env(&home, "beta");
    activate_config_env("beta").unwrap();
    activate_repo(&workdir, "alpha");

    let text = popup_text(&ModelMenu::Env(EnvMenu::new(&workdir)));
    assert!(
        text.contains("Repo Env: alpha | Global Env: beta | Effective: alpha"),
        "{text}"
    );
    assert!(text.contains("* alpha"), "{text}");
    assert!(!text.contains("* beta"), "{text}");
    assert!(text.contains("Enter use (repo)"), "{text}");
    assert!(text.contains("o off (repo)"), "{text}");
    assert!(!text.contains("stale"), "{text}");
}

#[test]
fn stale_marker_and_invalid_selection_are_visible_in_the_popup() {
    let root = tempfile::tempdir().unwrap();
    let (_guard, home, _repo, workdir) = repo_fixture(root.path());
    std::fs::create_dir_all(home.join(".opencoder")).unwrap();
    std::fs::write(home.join(".opencoder/active_env"), "gone\n").unwrap();

    let mut menu = EnvMenu::new(&workdir);
    assert!(menu.stale_marker);
    assert_eq!(menu.global_env.as_deref(), Some("gone"));
    let stale = popup_text(&ModelMenu::Env(menu));
    assert!(
        stale.contains("Repo Env: none | Global Env: gone | Effective: none"),
        "{stale}"
    );
    assert!(
        stale.contains("The global Env marker is stale and is being ignored."),
        "{stale}"
    );

    // An invalid repo selection takes precedence over the stale view: the
    // error names the selection and nothing claims the marker is ignored.
    set_repo_config_env(&workdir, "ghost").unwrap();
    menu = EnvMenu::new(&workdir);
    assert!(!menu.stale_marker);
    assert_eq!(menu.global_env, None);
    let text = popup_text(&ModelMenu::Env(menu));
    assert!(
        text.contains("Repo Env: none | Global Env: none | Effective: none"),
        "{text}"
    );
    assert!(
        text.contains("ghost"),
        "the selection error is shown: {text}"
    );
    assert!(!text.contains("stale and is being ignored"), "{text}");
}

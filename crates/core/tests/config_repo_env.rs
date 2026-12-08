//! Repo-level Env selection (`project.env` in the repo config files): it wins
//! over the global `active_env` marker, `""` switches it off, a missing or
//! invalid Env fails closed, and the set/clear helpers round-trip.

use std::path::{Path, PathBuf};

use opencoder_core::{
    activate_config_env, clear_repo_config_env, config_env_status_for, create_config_env,
    scoped_config_home, set_repo_config_env, Config, ConfigEnvSource, ConfigSaveRoute,
};

fn write_json(path: &Path, value: serde_json::Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, value.to_string()).unwrap();
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// A repo with a `.git` directory plus a nested working directory `pkg/src`.
fn repo_with_workdir() -> (tempfile::TempDir, PathBuf) {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let work = repo.path().join("pkg/src");
    std::fs::create_dir_all(&work).unwrap();
    (repo, work)
}

#[test]
fn repo_env_selection_beats_the_global_marker_and_routes_env_aware_saves() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let marker_env = create_config_env("marker").unwrap();
    let repo_env = create_config_env("team").unwrap();
    write_json(
        &marker_env.path.join("config.json"),
        serde_json::json!({"model": "marker/model"}),
    );
    write_json(
        &repo_env.path.join("config.json"),
        serde_json::json!({"model": "team/model"}),
    );
    let repo_file = repo.path().join("opencoder.json");
    write_json(&repo_file, serde_json::json!({"project": {"env": "team"}}));

    let status = config_env_status_for(&work).unwrap();
    assert_eq!(status.source, ConfigEnvSource::Repo);
    assert_eq!(status.repo_env.as_deref(), Some("team"));
    assert_eq!(status.global_env, None, "no marker exists yet");
    assert_eq!(status.active.as_deref(), Some("team"));
    assert_eq!(status.active_path, Some(repo_env.path.clone()));
    assert!(!status.stale_marker);

    activate_config_env("marker").unwrap();
    assert_eq!(
        Config::load(&work).unwrap().model,
        "team/model",
        "repo selection wins"
    );
    assert_eq!(
        config_env_status_for(&work).unwrap().global_env.as_deref(),
        Some("marker"),
        "the marker is still reported"
    );
    let target = Config::save_target_for(&work, ConfigSaveRoute::EnvAware).unwrap();
    assert_eq!(target.active_env.as_deref(), Some("team"));
    assert_eq!(target.path, repo_env.path.join("config.json"));
    let written = Config::save_with_route(
        &work,
        &serde_json::json!({"model": "team/saved"}),
        ConfigSaveRoute::EnvAware,
    )
    .unwrap();
    assert_eq!(written, repo_env.path.join("config.json"));
    assert_eq!(
        read_json(&marker_env.path.join("config.json"))["model"],
        "marker/model"
    );
    assert!(!repo.path().join(".opencoder").exists());

    // Without the repo selection the marker drives EnvAware again.
    std::fs::remove_file(&repo_file).unwrap();
    let target = Config::save_target_for(&work, ConfigSaveRoute::EnvAware).unwrap();
    assert_eq!(target.active_env.as_deref(), Some("marker"));
}

#[test]
fn empty_repo_env_disables_the_marker_env() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let marker_env = create_config_env("marker").unwrap();
    write_json(
        &marker_env.path.join("config.json"),
        serde_json::json!({"model": "marker/model"}),
    );
    let repo_hidden = repo.path().join(".opencoder/config.json");
    write_json(&repo_hidden, serde_json::json!({"model": "repo/model"}));
    activate_config_env("marker").unwrap();
    assert_eq!(Config::load(&work).unwrap().model, "marker/model");

    write_json(
        repo.path().join("opencoder.json").as_path(),
        serde_json::json!({"project": {"env": ""}}),
    );
    assert_eq!(
        Config::load(&work).unwrap().model,
        "repo/model",
        "off hides the marker Env"
    );
    let status = config_env_status_for(&work).unwrap();
    assert_eq!(status.source, ConfigEnvSource::None);
    assert_eq!(status.active, None);
    assert_eq!(status.repo_env, None, "off is not a name");
    assert_eq!(status.global_env.as_deref(), Some("marker"));
    let target = Config::save_target_for(&work, ConfigSaveRoute::EnvAware).unwrap();
    assert_eq!(target.route, ConfigSaveRoute::Project);
    assert!(target.active_env.is_none());
    assert_eq!(
        Config::save_with_route(
            &work,
            &serde_json::json!({"model": "repo/saved"}),
            ConfigSaveRoute::EnvAware,
        )
        .unwrap(),
        repo_hidden
    );
}

#[test]
fn missing_or_invalid_repo_env_fails_closed() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let legacy = repo.path().join("opencoder.json");
    for (selection, fragment) in [
        (serde_json::json!("ghost"), "does not exist"),
        (serde_json::json!("bad name"), "invalid Env"),
    ] {
        write_json(&legacy, serde_json::json!({"project": {"env": selection}}));
        let error = Config::load(&work).unwrap_err().to_string();
        assert!(error.contains(fragment), "{error}");
        assert!(Config::load_with_domain_values(&work, &["cli"]).is_err());
        assert!(Config::save_target_for(&work, ConfigSaveRoute::EnvAware).is_err());
        let error = config_env_status_for(&work).unwrap_err().to_string();
        assert!(error.contains(fragment), "{error}");
        // Non-Env routes do not resolve the Env: the Auto target is the
        // project file carrying the broken selection.
        let target = Config::save_target_for(&work, ConfigSaveRoute::Auto).unwrap();
        assert_eq!(target.path, legacy);
        assert_eq!(target.active_env, None);
        let saved = Config::save(&work, &serde_json::json!({"fps": 3}));
        if selection == serde_json::json!("bad name") {
            // Writing into that file would persist an invalid selection.
            let error = saved.unwrap_err().to_string();
            assert!(error.contains(fragment), "{error}");
            assert!(read_json(&legacy).get("fps").is_none());
        } else {
            assert_eq!(saved.unwrap(), legacy);
            assert_eq!(read_json(&legacy)["fps"], 3);
            assert_eq!(read_json(&legacy)["project"]["env"], "ghost");
        }
    }
}

/// Clearing is a no-op when nothing selects an Env: no empty project file
/// appears and a project file without the key is left byte-for-byte alone.
#[test]
fn clearing_without_any_repo_selection_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let repo_file = repo.path().join(".opencoder").join("config.json");

    assert_eq!(clear_repo_config_env(&work).unwrap(), repo_file);
    assert!(!repo_file.exists(), "no empty project file is created");
    assert!(!repo.path().join("opencoder.json").exists());
    assert!(!work.join("opencoder.json").exists());
    assert_eq!(config_env_status_for(&work).unwrap().repo_env, None);

    // A project file without `project.env` is not rewritten.
    let work_file = work.join("opencoder.json");
    let raw = "{\n  \"fps\": 3\n}\n";
    std::fs::write(&work_file, raw).unwrap();
    assert_eq!(
        clear_repo_config_env(&work).unwrap(),
        work_file,
        "the reported path is the file a selection would be saved to"
    );
    assert_eq!(std::fs::read_to_string(&work_file).unwrap(), raw);

    // Both files carry a selection: each is scrubbed (other keys survive) and
    // the most specific file written is reported.
    write_json(
        &work_file,
        serde_json::json!({"project": {"env": "a"}, "fps": 3}),
    );
    write_json(&repo_file, serde_json::json!({"project": {"env": "b"}}));
    assert_eq!(clear_repo_config_env(&work).unwrap(), work_file);
    let value = read_json(&work_file);
    assert!(value["project"].get("env").is_none());
    assert_eq!(value["fps"], 3);
    assert!(read_json(&repo_file)["project"].get("env").is_none());
    assert_eq!(config_env_status_for(&work).unwrap().repo_env, None);
    assert!(Config::load(&work).is_ok());
}

/// A `null` patch member is a delete everywhere, also under a parent the
/// patch introduces: `project.env: null` saved into a repo file without a
/// `project` object must never be stored as a literal null, which would read
/// as an explicit off and hide the global marker.
#[test]
fn null_patch_members_are_deleted_even_under_a_new_parent() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let marker_env = create_config_env("marker").unwrap();
    write_json(
        &marker_env.path.join("config.json"),
        serde_json::json!({"model": "marker/model"}),
    );
    activate_config_env("marker").unwrap();
    let repo_file = repo.path().join(".opencoder").join("config.json");
    write_json(&repo_file, serde_json::json!({"model": "openai/gpt-4o"}));

    let patch = serde_json::json!({
        "project": {"env": null},
        "modes": {"act": {"max_tokens": null}},
    });
    assert_eq!(Config::save(&work, &patch).unwrap(), repo_file);

    let value = read_json(&repo_file);
    assert_eq!(value["project"], serde_json::json!({}));
    assert_eq!(
        value["modes"],
        serde_json::json!({"act": {}}),
        "no literal null is stored under an introduced parent"
    );
    assert_eq!(value["model"], "openai/gpt-4o");
    let status = config_env_status_for(&work).unwrap();
    assert_eq!(status.repo_env, None, "unset, not an explicit off");
    assert_eq!(status.source, ConfigEnvSource::Global);
    assert_eq!(status.active.as_deref(), Some("marker"));
    assert_eq!(Config::load(&work).unwrap().model, "marker/model");
}

#[test]
fn set_and_clear_repo_config_env_round_trip() {
    let home = tempfile::tempdir().unwrap();
    let _guard = scoped_config_home(home.path().to_path_buf());
    let (repo, work) = repo_with_workdir();
    let repo_file = repo.path().join(".opencoder").join("config.json");
    assert_eq!(config_env_status_for(&work).unwrap().repo_env, None);
    assert!(set_repo_config_env(&work, "bad name").is_err());

    assert_eq!(set_repo_config_env(&work, "team").unwrap(), repo_file);
    assert_eq!(read_json(&repo_file)["project"]["env"], "team");
    // The Env does not exist yet: everything that resolves it fails closed,
    // and the selection can still be cleared.
    let error = config_env_status_for(&work).unwrap_err().to_string();
    assert!(error.contains("does not exist"), "{error}");
    assert!(Config::load(&work).is_err(), "a missing Env fails closed");

    assert_eq!(clear_repo_config_env(&work).unwrap(), repo_file);
    assert!(
        read_json(&repo_file)["project"].get("env").is_none(),
        "null merges as delete"
    );
    assert_eq!(config_env_status_for(&work).unwrap().repo_env, None);
    assert!(Config::load(&work).is_ok());

    // Once the Env exists the repo selection is reported as the source.
    create_config_env("team").unwrap();
    create_config_env("other").unwrap();
    set_repo_config_env(&work, "team").unwrap();
    let status = config_env_status_for(&work).unwrap();
    assert_eq!(status.source, ConfigEnvSource::Repo);
    assert_eq!(status.repo_env.as_deref(), Some("team"));
    assert_eq!(status.active.as_deref(), Some("team"));
    assert!(Config::load(&work).is_ok());
    clear_repo_config_env(&work).unwrap();

    // A workdir-level file (created later for other keys) takes over as the
    // Project target; clearing from the workdir still removes the repo's
    // lower-priority selection.
    std::fs::remove_file(&repo_file).unwrap();
    set_repo_config_env(repo.path(), "team").unwrap();
    let work_file = work.join("opencoder.json");
    write_json(&work_file, serde_json::json!({"model": "work/model"}));
    assert_eq!(
        config_env_status_for(&work).unwrap().repo_env.as_deref(),
        Some("team")
    );
    assert_eq!(
        set_repo_config_env(&work, "other").unwrap(),
        work_file,
        "the workdir file shadows the repo"
    );
    assert_eq!(
        config_env_status_for(&work).unwrap().repo_env.as_deref(),
        Some("other")
    );
    clear_repo_config_env(&work).unwrap();
    assert!(read_json(&work_file)["project"].get("env").is_none());
    assert!(
        read_json(&repo_file)["project"].get("env").is_none(),
        "the repo selection is scrubbed too"
    );
    assert_eq!(config_env_status_for(&work).unwrap().repo_env, None);
    assert!(Config::load(&work).is_ok());
}

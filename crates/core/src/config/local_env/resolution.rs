//! One-shot Env resolution shared by a complete config operation.
//!
//! Resolution is repo-first: a `project.env` selection in the project config
//! files wins over the global `~/.opencoder/active_env` marker and is strict
//! (a missing or invalid Env is an error). Without a repo selection the
//! marker-only view below applies with its lenient stale semantics.

use std::path::Path;

use crate::error::{CoreError, Result};

use super::super::repo::RepoEnvSelection;
use super::ConfigEnvInfo;

/// The Env state observed by one config load/save operation.
///
/// `Stale` is a readable marker that does not identify a real Env directory;
/// callers retain their normal non-Env fallback. Only I/O failures are errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigEnvResolution {
    Active(ConfigEnvInfo),
    NoEnv,
    Stale,
}

/// Borrow the active Env without consulting the filesystem again.
pub(crate) fn active_info(resolution: Option<&ConfigEnvResolution>) -> Option<&ConfigEnvInfo> {
    match resolution {
        Some(ConfigEnvResolution::Active(active)) => Some(active),
        Some(ConfigEnvResolution::NoEnv | ConfigEnvResolution::Stale) | None => None,
    }
}

/// Resolve the marker exactly once, preserving all non-NotFound I/O failures.
pub(crate) fn resolve_active_config_env() -> Result<ConfigEnvResolution> {
    let Some(bytes) = super::read_marker()? else {
        return Ok(ConfigEnvResolution::NoEnv);
    };
    let Some(name) = std::str::from_utf8(&bytes).ok().map(str::trim) else {
        return Ok(ConfigEnvResolution::Stale);
    };
    if super::validate_config_env_name(name).is_err() {
        return Ok(ConfigEnvResolution::Stale);
    }
    let path = super::config_env_dir(name)?;
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() && !crate::platform::fs::is_link(&metadata) => {
            Ok(ConfigEnvResolution::Active(ConfigEnvInfo {
                name: name.to_owned(),
                path,
                active: true,
            }))
        }
        Ok(_) => Ok(ConfigEnvResolution::Stale),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(ConfigEnvResolution::Stale)
        }
        Err(error) => Err(error.into()),
    }
}

/// Strict repo-aware resolution: `project.env` in the project config files
/// (`Off` -> no Env; a name -> that Env, which must exist and be valid) and
/// otherwise the marker-only [`resolve_active_config_env`].
pub fn resolve_config_env(workdir: &Path) -> Result<ConfigEnvResolution> {
    use super::super::repo::repo_env_selection;
    let name = match repo_env_selection(workdir)? {
        RepoEnvSelection::Off => return Ok(ConfigEnvResolution::NoEnv),
        RepoEnvSelection::Unset => return resolve_active_config_env(),
        RepoEnvSelection::Name(name) => name,
    };
    super::validate_config_env_name(&name).map_err(|error| {
        CoreError::Config(format!("repo config selects an invalid Env: {error}"))
    })?;
    let path = super::config_env_dir(&name)?;
    if super::real_directory(&path) {
        Ok(ConfigEnvResolution::Active(ConfigEnvInfo {
            name,
            path,
            active: true,
        }))
    } else {
        Err(CoreError::Config(format!(
            "repo config selects Env `{name}` but it does not exist ({})",
            path.display()
        )))
    }
}

/// Compatibility resolution for legacy helpers whose signatures cannot return
/// marker errors. Strict Core operations never use this after preflight.
pub(crate) fn active_config_env_resolution() -> ConfigEnvResolution {
    match resolve_active_config_env() {
        Ok(ConfigEnvResolution::Stale) => {
            tracing::warn!("ignoring stale active Env marker");
            ConfigEnvResolution::Stale
        }
        Ok(resolution) => resolution,
        Err(error) => {
            tracing::warn!("ignoring unreadable active Env marker: {error}");
            ConfigEnvResolution::NoEnv
        }
    }
}

/// Lenient [`resolve_config_env`] for helpers whose signatures cannot return
/// errors: a broken repo selection warns and resolves to no Env (fail closed),
/// mirroring the unreadable-marker branch of [`active_config_env_resolution`].
pub(crate) fn active_config_env_resolution_for(workdir: &Path) -> ConfigEnvResolution {
    match resolve_config_env(workdir) {
        Ok(ConfigEnvResolution::Stale) => {
            tracing::warn!("ignoring stale active Env marker");
            ConfigEnvResolution::Stale
        }
        Ok(resolution) => resolution,
        Err(error) => {
            tracing::warn!("ignoring invalid repo Env selection: {error}");
            ConfigEnvResolution::NoEnv
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{json, Value};

    use super::{
        active_config_env_resolution_for, resolve_active_config_env, resolve_config_env,
        ConfigEnvResolution,
    };
    use crate::config::env::scoped_config_home;
    use crate::config::local_env::{activate_config_env, create_config_env, ConfigEnvInfo};
    use crate::config::{Config, ConfigSaveRoute};

    fn write_json(path: &Path, value: Value) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, value.to_string()).unwrap();
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn resolution_distinguishes_absent_stale_active_and_io_errors() {
        let home = tempfile::tempdir().unwrap();
        let _guard = scoped_config_home(home.path().to_path_buf());
        assert_eq!(
            resolve_active_config_env().unwrap(),
            ConfigEnvResolution::NoEnv
        );

        let marker = super::super::marker_path().unwrap();
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, "missing\n").unwrap();
        assert_eq!(
            resolve_active_config_env().unwrap(),
            ConfigEnvResolution::Stale
        );

        let env = create_config_env("active").unwrap();
        activate_config_env("active").unwrap();
        match resolve_active_config_env().unwrap() {
            ConfigEnvResolution::Active(active) => {
                assert_eq!(active.name, "active");
                assert_eq!(active.path, env.path);
            }
            other => panic!("expected active Env, got {other:?}"),
        }

        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();
        assert!(resolve_active_config_env().is_err());
    }

    #[test]
    fn resolved_env_survives_marker_failure_during_load_and_mixed_save() {
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let _guard = scoped_config_home(home.path().to_path_buf());
        let env = create_config_env("stable").unwrap();
        write_json(
            &env.path.join("config.json"),
            json!({"model": "initial/model"}),
        );
        write_json(
            &env.path.join("cli.json"),
            json!({"initial-cli": {"enabled": true, "content": "initial"}}),
        );
        write_json(
            &env.path.join("skills.json"),
            json!({"initial-skill": {"enabled": true}}),
        );
        activate_config_env("stable").unwrap();
        let resolved = resolve_active_config_env().unwrap();

        // Simulate a failure immediately after the operation's one resolution.
        // Both internal pipelines must keep using `resolved`, not read again.
        let marker = super::super::marker_path().unwrap();
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();

        let loaded =
            Config::load_with_resolved_env(work.path(), None, true, Some(&resolved)).unwrap();
        assert_eq!(loaded.model, "initial/model");
        assert_eq!(loaded.enabled_cli()[0].0, "initial-cli");
        assert_eq!(loaded.enabled_skill_names(), ["initial-skill"]);

        Config::save_with_resolved_env(
            work.path(),
            &json!({
                "model": "saved/model",
                "cli": {"saved-cli": {"enabled": true, "content": "saved"}},
                "skills": {"saved-skill": {"enabled": true}}
            }),
            ConfigSaveRoute::EnvAware,
            Some(&resolved),
        )
        .unwrap();

        assert_eq!(
            read_json(&env.path.join("config.json"))["model"],
            "saved/model"
        );
        assert!(read_json(&env.path.join("cli.json"))["saved-cli"].is_object());
        assert!(read_json(&env.path.join("skills.json"))["saved-skill"].is_object());
        for wrong_scope in [
            work.path().join("opencoder.json"),
            work.path().join(".opencoder/cli.json"),
            work.path().join(".opencoder/skills.json"),
            home.path().join(".opencoder/config.json"),
            home.path().join(".opencoder/cli.json"),
            home.path().join(".opencoder/skills.json"),
        ] {
            assert!(!wrong_scope.exists(), "wrote {}", wrong_scope.display());
        }
    }
    #[test]
    fn repo_selection_names_the_env_and_beats_the_global_marker() {
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let _guard = scoped_config_home(home.path().to_path_buf());
        let marker_env = create_config_env("marker").unwrap();
        let repo_env = create_config_env("repo").unwrap();
        populate(&marker_env, "marker");
        populate(&repo_env, "repo");
        activate_config_env("marker").unwrap();
        write_json(
            &work.path().join("opencoder.json"),
            json!({"project": {"env": "repo"}}),
        );
        match resolve_config_env(work.path()).unwrap() {
            ConfigEnvResolution::Active(active) => {
                assert_eq!(active.name, "repo");
                assert_eq!(active.path, repo_env.path);
            }
            other => panic!("expected the repo Env, got {other:?}"),
        }
        // The marker-only view is unchanged by the repo selection.
        assert_eq!(
            resolve_active_config_env().unwrap(),
            ConfigEnvResolution::Active(ConfigEnvInfo {
                name: "marker".into(),
                path: marker_env.path.clone(),
                active: true,
            })
        );
        assert_eq!(
            Config::load(work.path()).unwrap().model,
            "repo/repo-model",
            "Config::load follows the repo selection"
        );
    }

    #[test]
    fn repo_off_hides_the_marker_and_unset_falls_back_to_it() {
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let _guard = scoped_config_home(home.path().to_path_buf());
        let marker_env = create_config_env("marker").unwrap();
        populate(&marker_env, "marker");
        activate_config_env("marker").unwrap();
        let legacy = work.path().join("opencoder.json");
        let project = work.path().join(".opencoder/config.json");

        assert_eq!(
            Config::load(work.path()).unwrap().model,
            "marker/marker-model"
        );
        write_json(&project, json!({"project": {"env": ""}}));
        assert_eq!(
            resolve_config_env(work.path()).unwrap(),
            ConfigEnvResolution::NoEnv
        );
        write_json(&legacy, json!({"model": "plain/model"}));
        assert_eq!(Config::load(work.path()).unwrap().model, "plain/model");

        write_json(&project, json!({"project": {"env": null}}));
        assert_eq!(
            resolve_config_env(work.path()).unwrap(),
            ConfigEnvResolution::NoEnv
        );
        write_json(&project, json!({"project": {}}));
        assert_eq!(
            resolve_config_env(work.path()).unwrap(),
            ConfigEnvResolution::Active(ConfigEnvInfo {
                name: "marker".into(),
                path: marker_env.path.clone(),
                active: true,
            }),
            "without project.env the marker applies again"
        );
    }

    #[test]
    fn missing_or_invalid_repo_env_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let _guard = scoped_config_home(home.path().to_path_buf());
        let legacy = work.path().join("opencoder.json");
        for (selection, fragment) in [
            (json!("ghost"), "does not exist"),
            (json!("bad name"), "invalid Env"),
            (json!(7), "project.env"),
        ] {
            write_json(&legacy, json!({"project": {"env": selection}}));
            let error = resolve_config_env(work.path()).unwrap_err().to_string();
            assert!(error.contains(fragment), "{error}");
            assert!(Config::load(work.path()).is_err(), "load must fail closed");
            assert_eq!(
                active_config_env_resolution_for(work.path()),
                ConfigEnvResolution::NoEnv,
                "the lenient wrapper falls back to no Env"
            );
        }
    }

    fn populate(env: &ConfigEnvInfo, label: &str) {
        write_json(
            &env.path.join("config.json"),
            json!({"model": format!("{label}/{label}-model")}),
        );
        write_json(
            &env.path.join("skills.json"),
            json!({"initial-skill": {"enabled": true}}),
        );
    }
}

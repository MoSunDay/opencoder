//! Local named configuration Envs (not process environment variables).
//!
//! An Env lives at `~/.opencoder/envs/<name>/`. The owner-only
//! `~/.opencoder/active_env` marker selects the interactive Env; a repo may
//! pin its own selection with `project.env` in its project config files,
//! which wins over the marker. All lookups are fresh, so switching
//! A -> B -> A never reuses a cached configuration.

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};
use serde_json::json;

use super::repo::{repo_env_selection, RepoEnvSelection};
use super::{Config, ConfigSaveRoute};

mod preflight;
mod resolution;

pub(crate) use resolution::{
    active_config_env_resolution, active_config_env_resolution_for, active_info,
    resolve_active_config_env,
};
pub use resolution::{resolve_config_env, ConfigEnvResolution};

const ACTIVE_MARKER: &str = "active_env";
const ENV_FILES: [&str; 3] = ["config.json", "cli.json", "skills.json"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigEnvInfo {
    pub name: String,
    pub path: PathBuf,
    pub active: bool,
}

/// Where the effective Env selection came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigEnvSource {
    /// `project.env` in the working directory's repo config.
    Repo,
    /// The global `~/.opencoder/active_env` marker.
    Global,
    /// No Env is active (unset, explicitly off, or a stale marker).
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigEnvStatus {
    pub active: Option<String>,
    pub active_path: Option<PathBuf>,
    pub stale_marker: bool,
    pub marker_path: PathBuf,
    /// Origin of the effective selection (see [`ConfigEnvSource`]).
    pub source: ConfigEnvSource,
    /// Repo selection name (`project.env`); `None` when unset or off.
    pub repo_env: Option<String>,
    /// Raw marker name, even when stale; `None` when no marker exists.
    pub global_env: Option<String>,
}

fn envs_root() -> Result<PathBuf> {
    super::env::global_opencoder_home()
        .map(|home| home.join("envs"))
        .ok_or_else(|| CoreError::Config("cannot resolve home for local Envs".into()))
}

fn marker_path() -> Result<PathBuf> {
    super::env::global_opencoder_home()
        .map(|home| home.join(ACTIVE_MARKER))
        .ok_or_else(|| CoreError::Config("cannot resolve home for active Env".into()))
}

pub fn validate_config_env_name(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && crate::platform::fs::valid_component(name);
    if valid {
        Ok(())
    } else {
        Err(CoreError::Config(format!(
            "invalid Env name `{name}`: use 1-64 ASCII letters, digits, '-' or '_', starting with a letter or digit"
        )))
    }
}

pub fn config_env_dir(name: &str) -> Result<PathBuf> {
    validate_config_env_name(name)?;
    Ok(envs_root()?.join(name))
}

fn real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|metadata| metadata.is_dir() && !crate::platform::fs::is_link(&metadata))
        .unwrap_or(false)
}

fn read_marker() -> Result<Option<Vec<u8>>> {
    match std::fs::read(marker_path()?) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn active_config_env() -> Option<ConfigEnvInfo> {
    match active_config_env_resolution() {
        ConfigEnvResolution::Active(active) => Some(active),
        ConfigEnvResolution::NoEnv | ConfigEnvResolution::Stale => None,
    }
}

/// Raw marker content (trimmed), even when it names no real Env; `None` when
/// no marker exists. I/O failures on the marker path are errors.
fn marker_name() -> Result<Option<String>> {
    Ok(read_marker()?
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|text| text.trim().to_owned()))
}

fn resolution_view(resolution: &ConfigEnvResolution) -> (Option<String>, Option<PathBuf>, bool) {
    match resolution {
        ConfigEnvResolution::Active(active) => {
            (Some(active.name.clone()), Some(active.path.clone()), false)
        }
        ConfigEnvResolution::NoEnv => (None, None, false),
        ConfigEnvResolution::Stale => (None, None, true),
    }
}

/// Marker-only status: `source` is `Global` or `None` and `repo_env` is
/// always `None`. Repo-aware callers use [`config_env_status_for`].
pub fn config_env_status() -> Result<ConfigEnvStatus> {
    let (active, active_path, stale_marker) = resolution_view(&resolve_active_config_env()?);
    Ok(ConfigEnvStatus {
        source: if active.is_some() {
            ConfigEnvSource::Global
        } else {
            ConfigEnvSource::None
        },
        repo_env: None,
        global_env: marker_name()?,
        active,
        active_path,
        stale_marker,
        marker_path: marker_path()?,
    })
}

/// Status as seen from `workdir`: a repo `project.env` selection (validated
/// strictly, like [`resolve_config_env`]) wins over the global marker.
pub fn config_env_status_for(workdir: &Path) -> Result<ConfigEnvStatus> {
    let resolution = resolve_config_env(workdir)?;
    let repo_env = match repo_env_selection(workdir)? {
        RepoEnvSelection::Name(name) => Some(name),
        RepoEnvSelection::Unset | RepoEnvSelection::Off => None,
    };
    let (active, active_path, stale_marker) = resolution_view(&resolution);
    let source = match (&resolution, &repo_env) {
        (ConfigEnvResolution::Active(_), Some(_)) => ConfigEnvSource::Repo,
        (ConfigEnvResolution::Active(_), None) => ConfigEnvSource::Global,
        _ => ConfigEnvSource::None,
    };
    Ok(ConfigEnvStatus {
        active,
        active_path,
        stale_marker,
        marker_path: marker_path()?,
        source,
        repo_env,
        global_env: marker_name()?,
    })
}

/// Pin the repo-level Env selection: `project.env = name` in the repo config
/// (Project save route, never global). The name is validated; the Env itself
/// may be created later, until then loads fail closed. Returns the file written.
pub fn set_repo_config_env(workdir: &Path, name: &str) -> Result<PathBuf> {
    validate_config_env_name(name)?;
    Config::save_with_route(
        workdir,
        &json!({"project": {"env": name}}),
        ConfigSaveRoute::Project,
    )
}

/// Remove the repo-level Env selection (the marker applies again). `null`
/// merges as a delete, so no `env` key is stored. Every project config file
/// that still carries `project.env` is scrubbed, so a lower-priority repo
/// selection cannot survive a clear issued from a sub-directory; the returned
/// path is the most specific file written. When no file selects an Env nothing
/// is written (no empty project file appears) and the returned path is the
/// file a repo selection would be saved to.
pub fn clear_repo_config_env(workdir: &Path) -> Result<PathBuf> {
    let patch = json!({"project": {"env": null}});
    let mut written = None;
    for path in super::repo::project_config_paths(workdir) {
        if project_file_selects_env(&path) == Some(true) {
            Config::save_to(&path, &patch)?;
            written.get_or_insert(path);
        }
    }
    match written {
        Some(path) => Ok(path),
        None => Ok(Config::save_target_for(workdir, ConfigSaveRoute::Project)?.path),
    }
}

/// `Some(true)` when the file parses to an object carrying `project.env`.
fn project_file_selects_env(path: &Path) -> Option<bool> {
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    Some(value.get("project").and_then(|p| p.get("env")).is_some())
}
fn info(name: &str, active: bool) -> Result<ConfigEnvInfo> {
    Ok(ConfigEnvInfo {
        name: name.to_owned(),
        path: config_env_dir(name)?,
        active,
    })
}

pub fn list_config_envs() -> Result<Vec<ConfigEnvInfo>> {
    let root = envs_root()?;
    let active = active_config_env().map(|env| env.name);
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if validate_config_env_name(&name).is_ok() {
                names.push(name);
            }
        }
    }
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let is_active = active.as_deref() == Some(name.as_str());
            info(&name, is_active)
        })
        .collect()
}

pub fn create_config_env(name: &str) -> Result<ConfigEnvInfo> {
    let directory = config_env_dir(name)?;
    let root = envs_root()?;
    crate::platform::fs::ensure_private_directory(&root)?;
    crate::platform::fs::create_private_directory(&directory).map_err(|error| {
        CoreError::Config(format!(
            "create Env `{name}` at {}: {error}",
            directory.display()
        ))
    })?;
    let result = ENV_FILES.iter().try_for_each(|file| {
        super::write_config_save(&directory.join(file), b"{}\n")?;
        Ok::<(), std::io::Error>(())
    });
    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(&directory);
        return Err(error.into());
    }
    let active = active_config_env().is_some_and(|env| env.name == name);
    info(name, active)
}

fn restore_marker(path: &Path, original: Option<&[u8]>) -> std::io::Result<()> {
    match original {
        Some(bytes) => super::write_config_save(path, bytes),
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        },
    }
}

/// Strict preflight of Env `name` that changes nothing on disk: the name must
/// be well-formed, the directory a real directory, and every Env file must
/// pass the checks a marker activation runs. The lenient loaders skip a
/// malformed Env silently, so callers that only point at an Env (a repo
/// `project.env` selection) run this first to reject it with a named error.
pub fn validate_config_env(name: &str) -> Result<()> {
    let directory = config_env_dir(name)?;
    validate_env_directory(name, &directory)
}

fn validate_env_directory(name: &str, directory: &Path) -> Result<()> {
    if !real_directory(directory) {
        return Err(CoreError::Config(format!("Env `{name}` does not exist")));
    }
    preflight::validate_env(directory)
}

pub fn activate_config_env(name: &str) -> Result<ConfigEnvStatus> {
    let directory = config_env_dir(name)?;
    validate_env_directory(name, &directory)?;
    let marker = marker_path()?;
    let original = read_marker()?;
    let attempted = (|| {
        super::write_config_save(&marker, format!("{name}\n").as_bytes())?;
        config_env_status()
    })();
    match attempted {
        Ok(status) => Ok(status),
        Err(error) => match restore_marker(&marker, original.as_deref()) {
            Ok(()) => Err(error),
            Err(rollback) => Err(CoreError::Config(format!(
                "Env activation failed ({error}); marker rollback also failed: {rollback}"
            ))),
        },
    }
}

pub fn deactivate_config_env() -> Result<ConfigEnvStatus> {
    let marker = marker_path()?;
    match std::fs::remove_file(marker) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    config_env_status()
}

pub fn delete_config_env(name: &str) -> Result<()> {
    let directory = config_env_dir(name)?;
    if !real_directory(&directory) {
        return Err(CoreError::Config(format!("Env `{name}` does not exist")));
    }
    if active_config_env().is_some_and(|env| env.name == name) {
        deactivate_config_env()?;
    }
    std::fs::remove_dir_all(directory)?;
    Ok(())
}

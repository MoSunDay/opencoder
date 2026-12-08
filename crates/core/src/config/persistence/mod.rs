//! Configuration persistence, separated from runtime configuration shape.
use super::*;

/// Selects where an explicit configuration save lands. `Auto` and `Project`
/// target repo scope only (the working directory, else its repo root) and never
/// the global files. `EnvAware` opts an entry point into the Env selected for
/// the working directory (repo selection, else global marker) and otherwise
/// falls back to `Auto`. Project/Global never implicitly intercept into an Env.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSaveRoute {
    Auto,
    EnvAware,
    ActiveEnv,
    Project,
    Global,
}

/// Resolved save destination suitable for TUI status and confirmation text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSaveTarget {
    pub route: ConfigSaveRoute,
    pub path: PathBuf,
    pub active_env: Option<String>,
}

fn resolve_for_route(
    route: ConfigSaveRoute,
    working_dir: &Path,
) -> Result<Option<local_env::ConfigEnvResolution>> {
    if matches!(
        route,
        ConfigSaveRoute::EnvAware | ConfigSaveRoute::ActiveEnv
    ) {
        local_env::resolve_config_env(working_dir).map(Some)
    } else {
        Ok(None)
    }
}

fn active_target(active_env: Option<&local_env::ConfigEnvResolution>) -> Option<ConfigSaveTarget> {
    local_env::active_info(active_env).map(|active| ConfigSaveTarget {
        route: ConfigSaveRoute::ActiveEnv,
        path: active.path.join("config.json"),
        active_env: Some(active.name.clone()),
    })
}

fn require_active_target(
    active_env: Option<&local_env::ConfigEnvResolution>,
) -> Result<ConfigSaveTarget> {
    active_target(active_env).ok_or_else(|| CoreError::Config("no active configuration Env".into()))
}

fn editable_target(candidates: impl IntoIterator<Item = PathBuf>, fallback: PathBuf) -> PathBuf {
    for path in candidates {
        if path.exists() {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if merge::has_editable_key(&value) {
                        return path;
                    }
                }
            }
        }
    }
    fallback
}

/// Repo-scope config.json target: the first project file (working directory,
/// then repo root) that already carries editable keys, else the repo root's
/// `.opencoder/config.json`. Global files are never chosen.
fn project_config_target(working_dir: &Path) -> ConfigSaveTarget {
    let fallback = repo::repo_root(working_dir)
        .join(".opencoder")
        .join("config.json");
    ConfigSaveTarget {
        route: ConfigSaveRoute::Project,
        path: editable_target(repo::project_config_paths(working_dir), fallback),
        active_env: None,
    }
}

/// `Auto` keeps the repo-scope project routing: project files only.
fn auto_target(working_dir: &Path) -> ConfigSaveTarget {
    project_config_target(working_dir)
}

fn project_target(working_dir: &Path) -> ConfigSaveTarget {
    project_config_target(working_dir)
}

fn domain_target(
    working_dir: &Path,
    key: &str,
    route: ConfigSaveRoute,
    active_env: Option<&local_env::ConfigEnvResolution>,
) -> Result<PathBuf> {
    let active = || {
        if !domain::supports_active_env(key) {
            return None;
        }
        let active = local_env::active_info(active_env)?;
        domain::domain_file_name(key).map(|file| active.path.join(file))
    };
    let target = match route {
        ConfigSaveRoute::Auto => domain::write_target(working_dir, key),
        ConfigSaveRoute::EnvAware => active().or_else(|| domain::write_target(working_dir, key)),
        ConfigSaveRoute::ActiveEnv if domain::supports_active_env(key) => {
            require_active_target(active_env)?;
            active()
        }
        ConfigSaveRoute::ActiveEnv => None,
        ConfigSaveRoute::Project => domain::write_target(working_dir, key),
        ConfigSaveRoute::Global => domain::global_domain_path(key),
    };
    target.ok_or_else(|| CoreError::Config(format!("no save target for domain `{key}`")))
}

fn target_for(
    working_dir: &Path,
    route: ConfigSaveRoute,
    active_env: Option<&local_env::ConfigEnvResolution>,
) -> Result<ConfigSaveTarget> {
    match route {
        ConfigSaveRoute::Auto => Ok(auto_target(working_dir)),
        ConfigSaveRoute::EnvAware => {
            Ok(active_target(active_env).unwrap_or_else(|| auto_target(working_dir)))
        }
        ConfigSaveRoute::ActiveEnv => require_active_target(active_env),
        ConfigSaveRoute::Project => Ok(project_target(working_dir)),
        ConfigSaveRoute::Global => Ok(ConfigSaveTarget {
            route,
            path: Config::global_config_path()?,
            active_env: None,
        }),
    }
}

/// `true` when the patch sets `project.env` (to any value, `null` included).
fn patch_gets_repo_env(patch: &serde_json::Value) -> bool {
    patch
        .get("project")
        .and_then(|project| project.get("env"))
        .is_some()
}

fn repo_env_route_error(target: &ConfigSaveTarget) -> CoreError {
    let scope = match target.route {
        ConfigSaveRoute::Global => "the global config",
        _ => "an active Env",
    };
    CoreError::Config(format!(
        "project.env is repo-scoped; save it with the Project route (repo config), not {scope}"
    ))
}

impl Config {
    /// Legacy target query. Interactive Env routing is explicit via
    /// [`ConfigSaveRoute::EnvAware`] or [`ConfigSaveRoute::ActiveEnv`].
    pub fn save_target(working_dir: &Path) -> PathBuf {
        auto_target(working_dir).path
    }

    /// Resolve a config.json destination with route metadata. This performs no
    /// writes. `EnvAware` resolves to the actual ActiveEnv/Project/Global route.
    pub fn save_target_for(working_dir: &Path, route: ConfigSaveRoute) -> Result<ConfigSaveTarget> {
        let active_env = resolve_for_route(route, working_dir)?;
        target_for(working_dir, route, active_env.as_ref())
    }

    /// Save through the repo-scope target selection (project files only,
    /// never global). Configuration entry points opt into Env routing with
    /// `EnvAware`.
    pub fn save(working_dir: &Path, patch: &serde_json::Value) -> Result<PathBuf> {
        Self::save_with_route(working_dir, patch, ConfigSaveRoute::Auto)
    }

    /// Save with explicit routing. Domain keys follow the same route as the
    /// config remainder, and the returned path is the actual file written.
    pub fn save_with_route(
        working_dir: &Path,
        patch: &serde_json::Value,
        route: ConfigSaveRoute,
    ) -> Result<PathBuf> {
        // Resolve once before any write. Every domain and config target below
        // consumes this snapshot, so a mixed save cannot change Env mid-write.
        let active_env = resolve_for_route(route, working_dir)?;
        Self::save_with_resolved_env(working_dir, patch, route, active_env.as_ref())
    }

    pub(super) fn save_with_resolved_env(
        working_dir: &Path,
        patch: &serde_json::Value,
        route: ConfigSaveRoute,
        active_env: Option<&local_env::ConfigEnvResolution>,
    ) -> Result<PathBuf> {
        let (remainder, domains) = domain::split_patch(patch);
        let remainder_target = if remainder
            .as_object()
            .is_some_and(|object| !object.is_empty())
        {
            Some(target_for(working_dir, route, active_env)?)
        } else {
            None
        };
        // `project.env` is repo-scoped: it must never ride along into the
        // global file or an Env, where the repo walk would not find it.
        if patch_gets_repo_env(patch) {
            if let Some(target) = remainder_target.as_ref().filter(|target| {
                target.route == ConfigSaveRoute::Global || target.active_env.is_some()
            }) {
                return Err(repo_env_route_error(target));
            }
        }
        let mut last_domain = None;
        for (key, value) in &domains {
            let written = if route == ConfigSaveRoute::Auto {
                domain::save_domain(working_dir, key, value)
            } else {
                let target = domain_target(working_dir, key, route, active_env)?;
                domain::save_domain_to(target, key, value)
            }
            .map_err(|e| CoreError::Config(format!("save domain `{key}`: {e}")))?;
            last_domain = Some(written);
        }
        if let Some(target) = remainder_target {
            return Self::save_to(&target.path, &remainder);
        }
        if let Some(target) = last_domain {
            return Ok(target);
        }
        let target = target_for(working_dir, route, active_env)?;
        Self::save_to(&target.path, patch)
    }

    /// Merge a patch into canonical global config, ignoring project and Env.
    /// The repo-scoped `project.env` key is rejected before anything is written.
    pub fn save_global(patch: &serde_json::Value) -> Result<PathBuf> {
        if patch_gets_repo_env(patch) {
            let target = ConfigSaveTarget {
                route: ConfigSaveRoute::Global,
                path: PathBuf::new(),
                active_env: None,
            };
            return Err(repo_env_route_error(&target));
        }
        let _ = Self::ensure_global_config()?;
        let target = Self::global_config_path()?;
        Self::save_to(&target, patch)
    }

    /// Merge `patch` into `target`. Nothing is created on disk before every
    /// validation passed: a refused save leaves no file and no parent directory
    /// behind (`write_config_save` creates the directory at write time).
    pub(super) fn save_to(target: &Path, patch: &serde_json::Value) -> Result<PathBuf> {
        let mut root: serde_json::Value = if target.exists() {
            let raw = std::fs::read_to_string(target)
                .map_err(|e| CoreError::Config(format!("read config {}: {e}", target.display())))?;
            match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(v) => v,
                Err(e) => {
                    if raw.trim().is_empty() {
                        serde_json::json!({})
                    } else {
                        return Err(CoreError::Config(format!(
                            "config file {} is corrupt: {e}; refusing to overwrite",
                            target.display()
                        )));
                    }
                }
            }
        } else {
            serde_json::json!({})
        };
        merge::merge_json(&mut root, patch);
        crate::provider::validate_protocol_patch(&root)?;
        super::project::validate(&root)?;
        if let Some(servers) = root.get("mcp_servers").and_then(|v| v.as_object()) {
            if let Some((offending, existing)) = mcp_guard::mcp_name_collision(servers) {
                return Err(CoreError::Config(mcp_guard::conflict_message(
                    &offending, &existing,
                )));
            }
        }
        model_guard::validate_model_values(&root)?;
        let pretty = serde_json::to_string_pretty(&root)?;
        write_config_save(target, pretty.as_bytes())?;
        Ok(target.to_path_buf())
    }
}

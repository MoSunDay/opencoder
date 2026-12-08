//! Domain config files (`mcp.json` / `cli.json` / `skills.json` /
//! `schedules.json`).
//!
//! The three map-shaped domains (`mcp_servers`, `cli`, `skills`) plus the
//! object-shaped `schedules` domain are hard-cut from `config.json`: they load
//! from — and save to — a dedicated domain file.
//! Lookup uses one effective file per domain (it shadows the others entirely —
//! no per-key merge across files, unlike `config.json` candidates):
//!
//! - `cli` / `skills`: active Env, project, global, then XDG.
//! - `mcp` / `schedules`: project, then global (their legacy routing).
//!
//! "Project" spans the working directory and then its repo root (see
//! `super::repo::repo_root`); saves always target project scope and never the
//! global files, seeding a brand-new file from the first lower-priority one
//! (copy-on-write) so global entries keep loading through the shadowing file.
//!
//! Explicit scoped-home and frozen loaders skip the interactive active Env;
//! operator loading reads only its own explicit directory.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::Config;

/// Domain key -> domain file name. Order defines the split/save routing order.
pub(crate) const DOMAIN_FILES: [(&str, &str); 4] = [
    ("mcp_servers", "mcp.json"),
    ("cli", "cli.json"),
    ("skills", "skills.json"),
    ("schedules", "schedules.json"),
];

/// Only these domains participate in interactive local-Env routing and XDG
/// fallback. MCP and schedules retain their original project/global behavior.
pub(crate) const ENV_DOMAIN_FILES: [(&str, &str); 2] =
    [("cli", "cli.json"), ("skills", "skills.json")];

/// Placeholder path piece for a non-domain key: never matches a real file, so
/// callers treat the result as "no domain file".
const NOT_A_DOMAIN_FILE: &str = "__not_a_domain__.json";

/// Resolve a top-level config key to its `(key, file)` table entry.
fn domain_entry(key: &str) -> Option<(&'static str, &'static str)> {
    DOMAIN_FILES.iter().find(|(k, _)| *k == key).copied()
}

/// `true` when `key` is routed to a dedicated domain file instead of
/// `config.json`.
pub(crate) fn is_domain_key(key: &str) -> bool {
    domain_entry(key).is_some()
}

pub(crate) fn supports_active_env(key: &str) -> bool {
    ENV_DOMAIN_FILES
        .iter()
        .any(|(candidate, _)| *candidate == key)
}

/// Strictly decode one Env domain file before activation. Normal interactive
/// loading remains tolerant; activation never switches to a malformed view.
pub(crate) fn validate_value(key: &str, value: &serde_json::Value) -> crate::Result<()> {
    fn decode<T: serde::de::DeserializeOwned>(
        key: &str,
        value: &serde_json::Value,
    ) -> crate::Result<()> {
        serde_json::from_value::<T>(value.clone())
            .map(|_| ())
            .map_err(|error| crate::CoreError::Config(format!("invalid {key} domain: {error}")))
    }
    match key {
        "mcp_servers" => decode::<HashMap<String, super::McpServerConfig>>(key, value),
        "cli" => decode::<HashMap<String, super::CliConfig>>(key, value),
        "skills" => decode::<HashMap<String, super::SkillConfig>>(key, value),
        "schedules" => decode::<super::SchedulesConfig>(key, value),
        _ => Err(crate::CoreError::Config(format!(
            "unknown config domain `{key}`"
        ))),
    }
}

/// The domain file name for `key` (`mcp_servers` -> `mcp.json`), or `None`.
pub(crate) fn domain_file_name(key: &str) -> Option<&'static str> {
    domain_entry(key).map(|(_, file)| file)
}

/// Every domain file name in table order, derived from [`DOMAIN_FILES`] so
/// the routing table stays the single source of truth. Published for
/// stat-fingerprint coverage checks outside this crate (worker config cache).
pub const fn domain_file_names() -> [&'static str; DOMAIN_FILES.len()] {
    let mut names = [""; DOMAIN_FILES.len()];
    let mut index = 0;
    while index < DOMAIN_FILES.len() {
        names[index] = DOMAIN_FILES[index].1;
        index += 1;
    }
    names
}

/// Project-scope domain files, most specific first: `<working_dir>/.opencoder/`
/// then `<repo_root>/.opencoder/` (see [`super::repo::repo_root`]). A
/// non-domain key yields one never-existing path (see [`NOT_A_DOMAIN_FILE`]).
pub(crate) fn project_domain_paths(working_dir: &Path, key: &str) -> Vec<PathBuf> {
    let file = domain_file_name(key).unwrap_or(NOT_A_DOMAIN_FILE);
    let root = super::repo::repo_root(working_dir);
    let mut dirs = vec![working_dir.to_path_buf()];
    if !dirs.contains(&root) {
        dirs.push(root);
    }
    dirs.into_iter()
        .map(|dir| dir.join(".opencoder").join(file))
        .collect()
}

/// XDG-scope domain file, when the key supports the XDG fallback.
fn xdg_domain_path_with_home(key: &str, home: Option<&Path>) -> Option<PathBuf> {
    if !supports_active_env(key) {
        return None;
    }
    Some(super::env::xdg_opencoder_home(home)?.join(domain_file_name(key)?))
}

/// Global-scope domain file: `<global_opencoder_home>/<domain>.json`. `None`
/// when the key is not a domain key or the home directory is unresolvable.
pub(crate) fn global_domain_path(key: &str) -> Option<PathBuf> {
    global_domain_path_with_home(key, None)
}

/// [`global_domain_path`] with the global home explicitly redirected (see
/// [`super::env::candidates_with_home`]); operator execution isolation pins
/// domain-file discovery to the execution's frozen home.
pub(crate) fn global_domain_path_with_home(key: &str, home: Option<&Path>) -> Option<PathBuf> {
    let file = domain_file_name(key).unwrap_or(NOT_A_DOMAIN_FILE);
    match home {
        Some(home) => Some(home.join(".opencoder").join(file)),
        None => super::env::global_opencoder_home().map(|home| home.join(file)),
    }
}

/// The single effective domain file: the project one if it exists, else the
/// global one if it exists, else `None` (nothing to load). Non-domain keys
/// (guarded by [`is_domain_key`]) resolve to no file.
pub(crate) fn effective_path(working_dir: &Path, key: &str) -> Option<PathBuf> {
    effective_path_with_home(working_dir, key, None)
}

/// [`effective_path`] with the global home redirected (see
/// [`global_domain_path_with_home`]). Explicit homes exclude the interactive
/// active Env; the legacy standalone view resolves it (repo-aware, lenient)
/// at most once.
pub(crate) fn effective_path_with_home(
    working_dir: &Path,
    key: &str,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let active_env = (home.is_none() && supports_active_env(key))
        .then(|| super::local_env::active_config_env_resolution_for(working_dir));
    effective_path_for_load(working_dir, key, home, active_env.as_ref())
}

pub(crate) fn effective_path_for_load(
    working_dir: &Path,
    key: &str,
    home: Option<&Path>,
    active_env: Option<&super::local_env::ConfigEnvResolution>,
) -> Option<PathBuf> {
    if !is_domain_key(key) {
        return None;
    }
    if supports_active_env(key) {
        if let Some(active) = super::local_env::active_info(active_env) {
            let path = active.path.join(domain_file_name(key)?);
            if path.exists() {
                return Some(path);
            }
        }
    }
    for project in project_domain_paths(working_dir, key) {
        if project.exists() {
            return Some(project);
        }
    }
    if let Some(global) = global_domain_path_with_home(key, home) {
        if global.exists() {
            return Some(global);
        }
    }
    xdg_domain_path_with_home(key, home).filter(|xdg| xdg.exists())
}

/// Write target for a domain patch: the first existing project file (working
/// directory, then repo root), else `<repo_root>/.opencoder/<domain>.json`,
/// created on save. Never the global file; non-domain keys yield `None`.
pub(crate) fn write_target(working_dir: &Path, key: &str) -> Option<PathBuf> {
    if !is_domain_key(key) {
        return None;
    }
    let mut paths = project_domain_paths(working_dir, key);
    let fallback = paths.pop();
    paths.into_iter().find(|path| path.exists()).or(fallback)
}

/// Read the effective domain file for `key`. Missing/empty -> `None`. Corrupt
/// or non-object JSON warns (mirroring how [`Config::load`] skips bad config
/// candidates) and is treated as absent — a bad domain file must not break
/// startup.
pub(crate) fn read_effective(working_dir: &Path, key: &str) -> Option<serde_json::Value> {
    read_effective_with_home(working_dir, key, None)
}

/// Read one explicit domain file (operator-plane source: the operator dir's
/// own `<domain>.json`). Same tolerate-corrupt semantics as
/// [`read_effective_with_home`]: missing/empty -> `None`, bad JSON warns and
/// reads as absent.
pub(crate) fn read_effective_from(path: &Path) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(v) if v.is_object() => Some(v),
        Ok(v) => {
            tracing::warn!(
                "domain file {} is valid JSON but not an object (got {}); ignoring",
                path.display(),
                json_kind(&v)
            );
            None
        }
        Err(e) => {
            tracing::warn!("domain file {} is corrupt: {e}; ignoring", path.display(),);
            None
        }
    }
}

/// [`read_effective`] with the global home redirected (see
/// [`effective_path_with_home`]).
pub(crate) fn read_effective_with_home(
    working_dir: &Path,
    key: &str,
    home: Option<&Path>,
) -> Option<serde_json::Value> {
    let path = effective_path_with_home(working_dir, key, home)?;
    read_effective_from(&path)
}

pub(crate) fn read_effective_for_load(
    working_dir: &Path,
    key: &str,
    home: Option<&Path>,
    active_env: Option<&super::local_env::ConfigEnvResolution>,
) -> Option<serde_json::Value> {
    let path = effective_path_for_load(working_dir, key, home, active_env)?;
    read_effective_from(&path)
}

fn json_kind(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// Read a domain file's current content as the pre-merge root: missing file
/// → `{}`; empty/whitespace file → `{}`; anything unparseable is corrupt
/// (error — callers refuse to overwrite). Shared by [`save_domain`] and
/// [`probe_mcp_conflict`] so the dry-run sees exactly what a save would.
fn read_root(target: &Path) -> anyhow::Result<serde_json::Value> {
    if !target.exists() {
        return Ok(serde_json::json!({}));
    }
    let raw = std::fs::read_to_string(target)
        .map_err(|e| anyhow::anyhow!("read {}: {e}", target.display()))?;
    match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(v) => Ok(v),
        // An empty/whitespace-only file is an empty object (matches a
        // freshly-created file); anything unparseable is corrupt.
        Err(_) if raw.trim().is_empty() => Ok(serde_json::json!({})),
        Err(e) => anyhow::bail!(
            "domain file {} is corrupt: {e}; refusing to overwrite",
            target.display()
        ),
    }
}

/// Merge `patch` into the project-scope domain file for `key` (see
/// [`write_target`]). A file created by this save is seeded (copy-on-write)
/// with the first existing lower-priority domain file it will shadow (the
/// later project paths, then global `~/.opencoder/<file>`, then XDG) so a
/// single saved entry does not hide the entries users already rely on.
/// Returns the path written.
pub(crate) fn save_domain(
    working_dir: &Path,
    key: &str,
    patch: &serde_json::Value,
) -> anyhow::Result<PathBuf> {
    let target = write_target(working_dir, key)
        .ok_or_else(|| anyhow::anyhow!("no write target for domain key `{key}`"))?;
    let seed = seed_source(working_dir, key, &target);
    save_domain_seeded(target, key, patch, seed.as_deref())
}

/// Lower-priority domain file to copy when `target` does not exist yet
/// (copy-on-write). A corrupt seed reads as absent, like on the load side.
fn seed_source(working_dir: &Path, key: &str, target: &Path) -> Option<PathBuf> {
    if target.exists() || !is_domain_key(key) {
        return None;
    }
    let mut lower_priority = project_domain_paths(working_dir, key)
        .into_iter()
        .skip_while(|path| path != target)
        .skip(1)
        .filter(|path| path.exists())
        .chain(global_domain_path(key).filter(|path| path.exists()))
        .chain(xdg_domain_path_with_home(key, None).filter(|path| path.exists()));
    lower_priority.next()
}

/// [`save_domain_to`] without seeding: the target's own content (or `{}`) is
/// the pre-merge root. Env and Global callers write into their own scope and
/// never inherit a lower-priority file.
pub(crate) fn save_domain_to(
    target: PathBuf,
    key: &str,
    patch: &serde_json::Value,
) -> anyhow::Result<PathBuf> {
    save_domain_seeded(target, key, patch, None)
}

fn save_domain_seeded(
    target: PathBuf,
    key: &str,
    patch: &serde_json::Value,
    seed: Option<&Path>,
) -> anyhow::Result<PathBuf> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut root: serde_json::Value = match seed {
        // Same tolerate-corrupt rule as loading: a bad seed is skipped.
        Some(source) => read_effective_from(source).unwrap_or_else(|| serde_json::json!({})),
        None => read_root(&target)?,
    };
    super::merge::merge_json(&mut root, patch);
    // A whole-domain `null` patch (e.g. `{"cli": null}` after `split_patch`)
    // must not write a literal 4-byte `null` file: `merge_json`'s fallthrough
    // branch clobbers `root` wholesale, which pollutes the user-visible file
    // and makes the *next* save start from `Null` and whole-replace again.
    // An empty object deletes every entry while keeping the file present (so
    // corrupt-refusal semantics keep applying); the same normalization
    // defensively rescues any other non-object result (e.g. a pre-existing
    // `null`/scalar file merged with a plain object patch).
    if !root.is_object() {
        root = serde_json::json!({});
    }
    // MCP name-collision guard (bug #14), checked on the merged map right
    // before serialization — a refused save leaves the file untouched. The
    // domain file's top level IS the server map (no `mcp_servers` envelope).
    if key == "mcp_servers" {
        if let Some(servers) = root.as_object() {
            if let Some((offending, existing)) = super::mcp_guard::mcp_name_collision(servers) {
                anyhow::bail!(
                    "{}",
                    super::mcp_guard::conflict_message(&offending, &existing)
                );
            }
        }
    }
    let pretty = serde_json::to_string_pretty(&root)?;
    super::write_config_save(&target, pretty.as_bytes())?;
    Ok(target)
}

/// Dry-run of the mcp guard inside [`save_domain`]: would the merge a
/// `Config::save(working_dir, patch)` performs for `mcp_servers` land on a
/// name collision? No disk access beyond reading the current target; returns
/// the [`super::mcp_guard::conflict_message`] on a hit. Read/target errors
/// yield `None` — the subsequent save surfaces them itself. Non-mcp domain
/// keys and config.json remainders are out of scope (they never carry
/// `mcp_servers`).
pub(crate) fn probe_mcp_conflict(working_dir: &Path, patch: &serde_json::Value) -> Option<String> {
    let (_, domains) = split_patch(patch);
    domains
        .iter()
        .filter(|(key, _)| *key == "mcp_servers")
        .find_map(|(key, value)| {
            let target = write_target(working_dir, key)?;
            // Mirror `save_domain`: a fresh target starts from its seed.
            let mut merged = match seed_source(working_dir, key, &target) {
                Some(source) => {
                    read_effective_from(&source).unwrap_or_else(|| serde_json::json!({}))
                }
                None => read_root(&target).ok()?,
            };
            super::merge::merge_json(&mut merged, value);
            let servers = merged.as_object()?;
            let (offending, existing) = super::mcp_guard::mcp_name_collision(servers)?;
            Some(super::mcp_guard::conflict_message(&offending, &existing))
        })
}

/// Pure patch split: extract top-level domain keys (values passed through
/// verbatim, including `null` deletions) and return `(config_remainder,
/// domain_entries)` where the remainder is a shallow copy without them.
pub(crate) fn split_patch(
    patch: &serde_json::Value,
) -> (serde_json::Value, Vec<(&'static str, serde_json::Value)>) {
    let mut remainder = serde_json::Map::new();
    let mut domains: Vec<(&'static str, serde_json::Value)> = Vec::new();
    if let Some(obj) = patch.as_object() {
        for (k, v) in obj {
            match domain_entry(k) {
                Some((key, _)) => domains.push((key, v.clone())),
                None => {
                    remainder.insert(k.clone(), v.clone());
                }
            }
        }
    }
    (serde_json::Value::Object(remainder), domains)
}

/// Apply one domain file's parsed JSON onto `cfg` (omitted fields preserve
/// siblings — the loops previously lived in `merge_into`). The three map
/// domains apply entry by entry; `schedules` merges the whole object (its
/// file body IS the config, there is no entry map). Non-object values and
/// unknown keys are ignored.
pub(crate) fn apply_domain(cfg: &mut Config, key: &str, value: &serde_json::Value) {
    let entries = match value.as_object() {
        Some(o) => o,
        None => return,
    };
    match key {
        "mcp_servers" => {
            for (name, sv) in entries {
                if let Some(sobj) = sv.as_object() {
                    let entry = cfg.mcp_servers.entry(name.clone()).or_default();
                    super::mcp::merge(entry, sobj);
                }
            }
        }
        "cli" => {
            for (name, cv) in entries {
                if let Some(cobj) = cv.as_object() {
                    let entry = cfg.cli.entry(name.clone()).or_default();
                    super::cli::merge(entry, cobj);
                }
            }
        }
        "skills" => {
            for (name, sv) in entries {
                if let Some(sobj) = sv.as_object() {
                    let entry = cfg.skills.entry(name.clone()).or_default();
                    super::skill::merge(entry, sobj);
                }
            }
        }
        // Not entry-shaped: schedules.json's top level IS the config body
        // (SchedulesConfig).
        "schedules" => super::schedule::merge(&mut cfg.schedules, entries),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_file_names_match_the_routing_table() {
        let names = domain_file_names();
        assert_eq!(names.len(), DOMAIN_FILES.len());
        for (entry, name) in DOMAIN_FILES.iter().zip(names) {
            assert_eq!(entry.1, name);
            assert!(name.ends_with(".json"));
        }
    }

    #[test]
    fn domain_key_table_maps_keys_to_files() {
        for key in ["mcp_servers", "cli", "skills", "schedules"] {
            assert!(is_domain_key(key), "{key} must be a domain key");
        }
        for key in ["model", "fps", "providers", "keymap", ""] {
            assert!(!is_domain_key(key), "{key} must not be a domain key");
        }
        assert_eq!(domain_file_name("mcp_servers"), Some("mcp.json"));
        assert_eq!(domain_file_name("cli"), Some("cli.json"));
        assert_eq!(domain_file_name("skills"), Some("skills.json"));
        assert_eq!(domain_file_name("schedules"), Some("schedules.json"));
        assert_eq!(domain_file_name("model"), None);
    }

    #[test]
    fn project_domain_paths_live_under_opencoder_dir() {
        let paths = project_domain_paths(Path::new("/w"), "skills");
        assert_eq!(paths, [PathBuf::from("/w/.opencoder/skills.json")]);
        // non-domain keys map to a never-existing placeholder path
        let foreign = project_domain_paths(Path::new("/w"), "fps");
        assert_eq!(
            foreign,
            [PathBuf::from("/w/.opencoder/__not_a_domain__.json")]
        );
    }

    #[test]
    fn project_domain_paths_add_the_repo_root_after_the_workdir() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".git")).unwrap();
        let nested = repo.path().join("pkg");
        assert_eq!(
            project_domain_paths(&nested, "cli"),
            [
                nested.join(".opencoder/cli.json"),
                repo.path().join(".opencoder/cli.json"),
            ]
        );
        // The repo root itself: one entry (no duplicates).
        assert_eq!(project_domain_paths(repo.path(), "cli").len(), 1);
    }

    #[test]
    fn global_domain_path_honors_scoped_home() {
        // Pure path construction (no filesystem touch): the scoped override
        // must redirect the global candidate, exactly like config.json.
        let probe = PathBuf::from("/scoped-home-probe");
        let _guard = super::super::env::scoped_config_home(probe.clone());
        assert_eq!(
            global_domain_path("mcp_servers"),
            Some(probe.join(".opencoder").join("mcp.json"))
        );
    }

    #[test]
    fn split_patch_separates_domain_keys_verbatim() {
        let patch = serde_json::json!({
            "fps": 20,
            "model": "prov/model",
            "skills": { "review": { "enabled": true } },
            "mcp_servers": { "srv": { "enabled": false } },
            "cli": null
        });
        let (remainder, domains) = split_patch(&patch);
        assert_eq!(
            remainder,
            serde_json::json!({ "fps": 20, "model": "prov/model" })
        );
        assert_eq!(domains.len(), 3, "all three domain keys extracted");
        // values pass through verbatim, nulls included (delete semantics)
        let by_key = |k: &str| {
            domains
                .iter()
                .find(|(dk, _)| *dk == k)
                .map(|(_, v)| v)
                .cloned()
        };
        assert_eq!(
            by_key("skills"),
            Some(serde_json::json!({ "review": { "enabled": true } }))
        );
        assert_eq!(by_key("cli"), Some(serde_json::Value::Null));
        assert_eq!(
            by_key("mcp_servers"),
            Some(serde_json::json!({ "srv": { "enabled": false } }))
        );
    }

    #[test]
    fn split_patch_empty_patch_yields_empty_split() {
        let (remainder, domains) = split_patch(&serde_json::json!({}));
        assert_eq!(remainder, serde_json::json!({}));
        assert!(domains.is_empty());
    }

    #[test]
    fn apply_domain_routes_entries_to_the_right_field() {
        let mut cfg = Config::default();
        apply_domain(
            &mut cfg,
            "mcp_servers",
            &serde_json::json!({ "srv": { "enabled": true, "command": "npx" } }),
        );
        apply_domain(
            &mut cfg,
            "cli",
            &serde_json::json!({ "git": { "enabled": true, "content": "c" } }),
        );
        apply_domain(
            &mut cfg,
            "skills",
            &serde_json::json!({ "review": { "enabled": true } }),
        );
        assert_eq!(cfg.mcp_servers.len(), 1);
        assert_eq!(cfg.mcp_servers["srv"].command.as_deref(), Some("npx"));
        assert_eq!(cfg.cli.len(), 1);
        assert_eq!(cfg.cli["git"].content, "c");
        assert_eq!(cfg.enabled_skill_names(), vec!["review".to_string()]);
    }

    #[test]
    fn apply_domain_entry_merge_preserves_siblings_and_toggles() {
        let mut cfg = Config::default();
        apply_domain(
            &mut cfg,
            "skills",
            &serde_json::json!({ "a": { "enabled": true }, "b": { "enabled": true } }),
        );
        // second patch toggles only `a`; sibling `b` must survive
        apply_domain(
            &mut cfg,
            "skills",
            &serde_json::json!({ "a": { "enabled": false } }),
        );
        assert!(!cfg.skills["a"].enabled, "patch must toggle `a` off");
        assert!(cfg.skills["b"].enabled, "sibling `b` must survive");
        assert_eq!(cfg.enabled_skill_names(), vec!["b".to_string()]);
    }

    #[test]
    fn apply_domain_ignores_non_object_values_and_unknown_keys() {
        let mut cfg = Config::default();
        apply_domain(&mut cfg, "skills", &serde_json::json!(null));
        apply_domain(&mut cfg, "skills", &serde_json::json!([1, 2]));
        apply_domain(&mut cfg, "skills", &serde_json::json!("str"));
        apply_domain(&mut cfg, "fps", &serde_json::json!({ "x": 1 }));
        assert!(cfg.skills.is_empty(), "non-object values apply nothing");
    }

    /// Regression (moved from merge.rs when the domain loops moved here):
    /// mcp server `env` values must run through `env::resolve_env` —
    /// brace-indirected `{VAR}` values resolve against the process env (empty
    /// when unset), plain values are kept verbatim. Parallel safe: only a
    /// getenv of a never-set var.
    #[test]
    fn apply_domain_resolves_mcp_env_indirection() {
        let mut cfg = Config::default();
        apply_domain(
            &mut cfg,
            "mcp_servers",
            &serde_json::json!({
                "zai-vision": {
                    "enabled": true,
                    "command": "npx",
                    "args": ["-y", "@z_ai/mcp-server@latest"],
                    "env": {
                        "Z_AI_MODE": "ZHIPU",
                        "OPENCODER_TEST_UNSET_KEY": "{OPENCODER_TEST_UNSET_KEY_DOES_NOT_EXIST}"
                    }
                }
            }),
        );
        let srv = cfg
            .mcp_servers
            .get("zai-vision")
            .expect("mcp server applied from domain file object");
        assert!(srv.enabled);
        assert_eq!(srv.command.as_deref(), Some("npx"));
        assert_eq!(srv.args, vec!["-y", "@z_ai/mcp-server@latest"]);
        // literal value (no braces) kept verbatim
        assert_eq!(srv.env.get("Z_AI_MODE").map(String::as_str), Some("ZHIPU"));
        // brace-indirected value routed through resolve_env; unset var -> ""
        assert_eq!(
            srv.env.get("OPENCODER_TEST_UNSET_KEY").map(String::as_str),
            Some("")
        );
    }

    /// Thread-local home isolation for `save_domain` tests: without it the
    /// global write target would be the real `~/.opencoder/<domain>.json`.
    /// With the tempdir as both working dir and home, every fallback layer
    /// resolves inside it (project == global path, no active env marker).
    fn scoped_save_home(dir: &std::path::Path) -> super::super::env::ScopedConfigHome {
        super::super::env::scoped_config_home(dir.to_path_buf())
    }

    // --- Bug #12: whole-domain null patch must not write a literal `null` ---

    #[test]
    fn save_domain_whole_null_empties_existing_file_to_object() {
        let dir = tempfile::tempdir().unwrap();
        let _home = scoped_save_home(dir.path());
        let file = dir.path().join(".opencoder").join("mcp.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r#"{ "a": { "enabled": true }, "b": { "enabled": false } }"#,
        )
        .unwrap();
        let written = save_domain(dir.path(), "mcp_servers", &serde_json::Value::Null)
            .expect("whole-domain null save must succeed");
        assert_eq!(written, file, "existing project file is the write target");
        let raw = std::fs::read_to_string(&file).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("file must stay parseable, got {raw:?}: {e}"));
        assert_eq!(parsed, serde_json::json!({}), "must be `{{}}`, not `null`");
    }

    #[test]
    fn save_domain_whole_null_on_empty_dir_writes_empty_object() {
        let dir = tempfile::tempdir().unwrap();
        let _home = scoped_save_home(dir.path());
        let written = save_domain(dir.path(), "cli", &serde_json::Value::Null)
            .expect("whole-domain null save into a fresh dir must succeed");
        assert!(written.exists(), "file is created (not deleted) on save");
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&written).unwrap())
                .expect("file must be parseable JSON, not a bare `null`");
        assert_eq!(parsed, serde_json::json!({}));
    }

    #[test]
    fn save_domain_after_whole_null_keeps_new_entries_and_deletions() {
        let dir = tempfile::tempdir().unwrap();
        let _home = scoped_save_home(dir.path());
        let file = dir.path().join(".opencoder").join("mcp.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, r#"{ "stale": { "enabled": true } }"#).unwrap();

        save_domain(dir.path(), "mcp_servers", &serde_json::Value::Null).unwrap();
        let after_null: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(after_null, serde_json::json!({}));

        // Pre-fix this started from a literal `null` root, so a follow-up
        // entry-deletion patch whole-replaced instead of merging, and a new
        // entry landed on a non-object root.
        save_domain(
            dir.path(),
            "mcp_servers",
            &serde_json::json!({ "fresh": { "enabled": true } }),
        )
        .unwrap();
        let after_add: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            after_add,
            serde_json::json!({ "fresh": { "enabled": true } }),
            "new entry must land on the normalized `{{}}` root"
        );

        save_domain(
            dir.path(),
            "mcp_servers",
            &serde_json::json!({ "fresh": null }),
        )
        .unwrap();
        let after_del: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            after_del,
            serde_json::json!({}),
            "entry-level null deletion must remove the key, not write a null entry"
        );
    }
}

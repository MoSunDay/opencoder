//! Minimum-privilege home directory layout, read-only config/skills freezing, and
//! control-plane secret scrubbing for isolated persistent Operators (03-1).
//!
//! Enforced layout under `/home/<operator>`:
//! - `/home/<operator>`                      : `<uid>:<gid> 0700`
//! - `/home/<operator>/workspace`            : `<uid>:<gid> 0700`
//! - `/home/<operator>/tmp`                  : `<uid>:<gid> 0700`
//! - `/home/<operator>/.opencoder`           : `root:<gid>  0550`
//! - `/home/<operator>/.opencoder/config.json`: `root:<gid>  0440` (sanitized)
//! - `/home/<operator>/.opencoder/skills`    : `root:<gid>  0555` dirs / `0444` files
//! - `/home/<operator>/.opencoder/user-skills`: `<uid>:<gid> 0700`

use anyhow::{bail, ensure, Context, Result};
use opencoder_core::Config;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

#[cfg(target_os = "linux")]
use crate::layout::DirectoryLayout;
#[cfg(target_os = "linux")]
use crate::operations::operator_env::{
    linux_identity, snapshot_path, validate_snapshot, write_snapshot,
};

/// Environment variable names carrying control-plane / admin / node / foreign-operator
/// credentials that MUST NEVER be persisted into an isolated Operator's config snapshot.
const SENSITIVE_EXACT_KEYS: &[&str] = &[
    "OPENCODER_SERVER_TOKEN",
    "OPENCODER_ADMIN_TOKEN",
    "OPENCODER_NODE_TOKEN",
    "OPENCODER_CONTROL_TOKEN",
    "OPENCODER_API_TOKEN",
    "OPENCODER_AUTH_TOKEN",
    "OPENCODER_JWT_SECRET",
    "OPENCODER_TOKEN",
];

const SENSITIVE_ENV_VARS_TO_AUDIT: &[&str] = &[
    "OPENCODER_SERVER_TOKEN",
    "OPENCODER_ADMIN_TOKEN",
    "OPENCODER_NODE_TOKEN",
    "OPENCODER_JWT_SECRET",
];

/// Returns `true` when an environment variable key looks like a control-plane admin,
/// node, or foreign-operator credential that must be scrubbed from Operator snapshots.
pub fn is_sensitive_control_plane_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    if SENSITIVE_EXACT_KEYS.contains(&upper.as_str()) {
        return true;
    }
    upper.starts_with("OPENCODER_ADMIN_")
        || upper.starts_with("OPENCODER_SERVER_")
        || upper.starts_with("OPENCODER_NODE_")
        || upper.starts_with("OPENCODER_CONTROL_")
        || upper.starts_with("OPENCODER_OPERATOR_")
        || upper.starts_with("OPENCODER_AUTH_")
        || upper.ends_with("_ADMIN_TOKEN")
        || upper.ends_with("_SERVER_TOKEN")
        || upper.ends_with("_NODE_TOKEN")
}

fn scrub_btree_env(map: &mut BTreeMap<String, String>) {
    map.retain(|k, _| !is_sensitive_control_plane_key(k));
}

fn scrub_hash_env(map: &mut HashMap<String, String>) {
    map.retain(|k, _| !is_sensitive_control_plane_key(k));
}

/// Produce a sanitized clone of `config` safe to freeze at
/// `/home/<operator>/.opencoder/config.json` (`root:<gid> 0440`):
/// - Clears `opencoder_server` connection details;
/// - Disables node-level `agent.nfs` infrastructure toggles;
/// - Strips control-plane Admin/Server/Node/Operator tokens from `agent.codex.envs`,
///   `agent.runtime.profiles`, `agent.runtime.archived`, and `mcp_servers.*.env`;
/// - Preserves active LLM provider/model settings required by the session runner.
pub fn sanitize_operator_config_snapshot(config: &Config) -> Config {
    let mut clean = config.clone();
    clean.opencoder_server.enabled = false;
    clean.opencoder_server.url.clear();
    clean.agent.nfs.enabled = false;
    if let Some(ref mut codex) = clean.agent.codex {
        scrub_btree_env(&mut codex.envs);
    }
    for profile in clean.agent.runtime.profiles.values_mut() {
        scrub_btree_env(&mut profile.settings.envs);
    }
    clean.agent.runtime.archived.clear();
    for mcp in clean.mcp_servers.values_mut() {
        scrub_hash_env(&mut mcp.env);
    }
    clean
}

/// Verify no active control-plane daemon token leaked into a serialized config snapshot.
pub fn verify_no_control_plane_secret_leaked(
    snapshot_json: &str,
    forbidden_values: &[&str],
) -> Result<()> {
    for &secret in forbidden_values {
        let trimmed = secret.trim();
        if trimmed.len() >= 8 && snapshot_json.contains(trimmed) {
            bail!(
                "refusing to write operator config snapshot: control-plane secret value detected"
            );
        }
    }
    let parsed: serde_json::Value =
        serde_json::from_str(snapshot_json).context("parse sanitized operator config snapshot")?;
    ensure!(
        parsed["opencoder_server"]["enabled"] != serde_json::Value::Bool(true),
        "sanitized operator config snapshot must not enable opencoder_server"
    );
    Ok(())
}

/// Serialize a sanitized `Config` snapshot and audit it against live control-plane
/// secret environment variables on the host process.
pub fn serialize_sanitized_snapshot(config: &Config) -> Result<String> {
    let clean = sanitize_operator_config_snapshot(config);
    let body = serde_json::to_string_pretty(&clean)?;
    let live_secrets: Vec<String> = SENSITIVE_ENV_VARS_TO_AUDIT
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter(|val| val.trim().len() >= 8)
        .collect();
    let refs: Vec<&str> = live_secrets.iter().map(String::as_str).collect();
    verify_no_control_plane_secret_leaked(&body, &refs)?;
    Ok(body)
}

/// Recursively freeze a read-only skill tree as `root:<gid>` with `0555` on
/// directories and `0444` on regular files, rejecting symlinks.
#[cfg(target_os = "linux")]
pub fn freeze_skills_tree_readonly(root: &Path, gid: u32) -> Result<()> {
    let meta = std::fs::symlink_metadata(root)?;
    ensure!(
        !meta.file_type().is_symlink(),
        "refusing to freeze symlink inside skills tree: {}",
        root.display()
    );
    if meta.is_dir() {
        // Temporarily ensure root can traverse/inspect entries, then seal 0555 bottom-up.
        linux_identity::chown_one(root, &meta, 0, gid)?;
        linux_identity::set_mode(root, 0o755)?;
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            freeze_skills_tree_readonly(&entry.path(), gid)?;
        }
        linux_identity::set_mode(root, 0o555)?;
    } else if meta.is_file() {
        linux_identity::chown_one(root, &meta, 0, gid)?;
        linux_identity::set_mode(root, 0o444)?;
    }
    Ok(())
}

/// Temporarily relax directory modes under `root` to `0755` so root-owned skill
/// refreshes can add/update files cleanly before re-freezing to `0555`/`0444`.
#[cfg(target_os = "linux")]
fn unseal_dir_tree_for_sync(root: &Path) -> Result<()> {
    if !root.exists() {
        return Ok(());
    }
    let meta = std::fs::symlink_metadata(root)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(());
    }
    linux_identity::set_mode(root, 0o755)?;
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if let Ok(m) = std::fs::symlink_metadata(&path) {
            if m.is_dir() && !m.file_type().is_symlink() {
                unseal_dir_tree_for_sync(&path)?;
            }
        }
    }
    Ok(())
}

/// Enforce the full minimal-privilege home layout for a persistent isolated Operator,
/// writing the sanitized read-only `config.json` (`root:<gid> 0440`) and freezing
/// `.opencoder/skills` (`root:<gid> 0555`/`0444`) while leaving `.opencoder/user-skills`
/// (`<uid>:<gid> 0700`) writable by the Operator.
#[cfg(target_os = "linux")]
pub fn materialize_frozen_config_and_skills(
    layout: &DirectoryLayout,
    config: &Config,
    home: &Path,
    uid: u32,
    gid: u32,
) -> Result<()> {
    let opencoder_dir = home.join(".opencoder");
    std::fs::create_dir_all(&opencoder_dir)?;
    let oc_meta = std::fs::symlink_metadata(&opencoder_dir)?;
    ensure!(
        oc_meta.is_dir() && !oc_meta.file_type().is_symlink(),
        "operator .opencoder path {} must be a real directory",
        opencoder_dir.display()
    );
    // Open `.opencoder` for root sync, then seal back to `0550` at the end.
    linux_identity::chown_one(&opencoder_dir, &oc_meta, 0, gid)?;
    linux_identity::set_mode(&opencoder_dir, 0o750)?;

    let user_skills = opencoder_dir.join("user-skills");
    std::fs::create_dir_all(&user_skills)?;
    let us_meta = std::fs::symlink_metadata(&user_skills)?;
    ensure!(
        us_meta.is_dir() && !us_meta.file_type().is_symlink(),
        "operator user-skills {} must be a real directory",
        user_skills.display()
    );
    linux_identity::chown_one(&user_skills, &us_meta, uid, gid)?;
    linux_identity::set_mode(&user_skills, 0o700)?;

    let snapshot = snapshot_path(home);
    if !snapshot.is_file() {
        let sanitized = serialize_sanitized_snapshot(config)?;
        write_snapshot(&snapshot, &sanitized)?;
    }
    let snap_meta = std::fs::symlink_metadata(&snapshot)?;
    linux_identity::chown_one(&snapshot, &snap_meta, 0, gid)?;
    linux_identity::set_mode(&snapshot, 0o440)?;
    validate_snapshot(&snapshot)?;

    let skills_dir = opencoder_dir.join("skills");
    unseal_dir_tree_for_sync(&skills_dir)?;
    crate::operations::operator_config::freeze_skills(layout, home)?;
    if skills_dir.exists() {
        freeze_skills_tree_readonly(&skills_dir, gid)?;
    }

    // Seal `.opencoder` strictly read+traverse for `<gid>` (0550) so `<uid>` cannot
    // unlink or replace `config.json` or `skills/`.
    linux_identity::set_mode(&opencoder_dir, 0o550)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencoder_core::config::McpServerConfig;
    use opencoder_core::harness::{CodexSettings, Versioned};

    #[test]
    fn sanitize_strips_control_plane_tokens_and_server_connection_while_keeping_llm_model() {
        let mut cfg = Config {
            model: "openai/gpt-operator".into(),
            ..Default::default()
        };
        cfg.opencoder_server.enabled = true;
        cfg.opencoder_server.url = "http://127.0.0.1:8091".into();
        cfg.agent.nfs.enabled = true;

        let mut codex = CodexSettings::default();
        codex
            .envs
            .insert("OPENCODER_SERVER_TOKEN".into(), "secret-admin-9999".into());
        codex
            .envs
            .insert("OPENCODER_ADMIN_TOKEN".into(), "admin-tok-8888".into());
        codex
            .envs
            .insert("OPENCODER_OPERATOR_ALICE_KEY".into(), "alice-secret".into());
        codex.envs.insert("SAFE_TOOL_FLAG".into(), "enabled".into());
        cfg.agent.codex = Some(codex.clone());
        cfg.agent.runtime.profiles.insert(
            "default".into(),
            Versioned {
                revision: 1,
                settings: codex,
            },
        );
        cfg.agent
            .runtime
            .archived
            .insert("legacy_admin_secret".into(), serde_json::json!("leaked"));

        let mut mcp = McpServerConfig::default();
        mcp.env
            .insert("OPENCODER_NODE_TOKEN".into(), "node-secret-7777".into());
        mcp.env.insert("SAFE_MCP_VAR".into(), "ok".into());
        cfg.mcp_servers.insert("tools".into(), mcp);

        let clean = sanitize_operator_config_snapshot(&cfg);
        assert_eq!(clean.model, "openai/gpt-operator");
        assert!(!clean.opencoder_server.enabled);
        assert!(clean.opencoder_server.url.is_empty());
        assert!(!clean.agent.nfs.enabled);
        assert!(clean.agent.runtime.archived.is_empty());

        let clean_codex = clean.agent.codex.as_ref().unwrap();
        assert!(!clean_codex.envs.contains_key("OPENCODER_SERVER_TOKEN"));
        assert!(!clean_codex.envs.contains_key("OPENCODER_ADMIN_TOKEN"));
        assert!(!clean_codex
            .envs
            .contains_key("OPENCODER_OPERATOR_ALICE_KEY"));
        assert_eq!(
            clean_codex.envs.get("SAFE_TOOL_FLAG").map(String::as_str),
            Some("enabled")
        );

        let clean_mcp = clean.mcp_servers.get("tools").unwrap();
        assert!(!clean_mcp.env.contains_key("OPENCODER_NODE_TOKEN"));
        assert_eq!(
            clean_mcp.env.get("SAFE_MCP_VAR").map(String::as_str),
            Some("ok")
        );

        let json = serde_json::to_string_pretty(&clean).unwrap();
        verify_no_control_plane_secret_leaked(&json, &["secret-admin-9999", "node-secret-7777"])
            .unwrap();
    }

    #[test]
    fn verify_no_control_plane_secret_leaked_rejects_embedded_daemon_token() {
        let bad = r#"{"opencoder_server":{"enabled":false,"url":""},"model":"x","note":"tok-super-secret-123"}"#;
        assert!(verify_no_control_plane_secret_leaked(bad, &["tok-super-secret-123"]).is_err());
    }
}

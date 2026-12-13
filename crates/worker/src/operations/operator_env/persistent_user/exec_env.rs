//! Multi-session materialization & resolution for persistent isolated Operators (02-3).
//!
//! Multiple concurrent sessions bound to the same persistent Operator share its
//! `/home/<operator>` home directory and fixed `RunAsIdentity { uid, gid, groups, username }`,
//! never spawn ephemeral `ocop-operator-*` accounts, and never destroy the Linux user
//! when an individual session reaches a terminal state or is deleted.

use super::{validate_persistent_home, validate_persistent_username};
use crate::layout::DirectoryLayout;
use crate::operations::operator_env::{
    snapshot_path, validate_snapshot, write_snapshot, OperatorEnvKind, OperatorEnvironment,
};
use anyhow::{bail, ensure, Context, Result};
use opencoder_core::fleet::{is_forbidden_system_path, OperatorRole, OperatorSpec};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[cfg(target_os = "linux")]
use super::{os, MIN_MANAGED_UID};
#[cfg(target_os = "linux")]
use crate::operations::operator_env::linux_identity;

/// Per-operator mutex serializing only the one-time `/home/<op>` snapshot/skills
/// bootstrap so concurrent sessions on the same Operator never race on config/skill writes.
fn bootstrap_lock(operator_id: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(operator_id.to_owned())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Resolve and validate an optional session working directory inside `/home/<operator>`
/// or an explicitly authorized `path_grants` subtree. Defaults to `/home/<operator>/workspace`.
pub fn resolve_requested_cwd(
    home: &Path,
    spec: &OperatorSpec,
    requested_cwd: Option<&str>,
) -> Result<PathBuf> {
    let default_ws = home.join("workspace");
    let Some(raw) = requested_cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_ws);
    };
    ensure!(
        !raw.contains('\0') && raw.len() <= 1024,
        "requested workdir is invalid or too long"
    );
    let candidate = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        default_ws.join(raw)
    };
    for comp in candidate.components() {
        ensure!(
            !matches!(comp, Component::ParentDir),
            "requested workdir must not contain '..': {raw}"
        );
    }
    ensure!(
        candidate.is_dir(),
        "requested workdir does not exist or is not a directory: {}",
        candidate.display()
    );
    let canonical = candidate
        .canonicalize()
        .with_context(|| format!("canonicalize requested workdir {}", candidate.display()))?;
    let canonical_str = canonical.to_string_lossy();
    ensure!(
        !is_forbidden_system_path(&canonical_str),
        "requested workdir cannot target system directory: {}",
        canonical.display()
    );

    let canonical_home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    if canonical.starts_with(&canonical_home) {
        return Ok(canonical);
    }
    for grant in &spec.path_grants {
        let grant_path = Path::new(&grant.path);
        let canonical_grant = grant_path
            .canonicalize()
            .unwrap_or_else(|_| grant_path.to_path_buf());
        if canonical.starts_with(&canonical_grant) {
            return Ok(canonical);
        }
    }
    bail!(
        "requested workdir '{}' is outside operator home '{}' and authorized path_grants",
        canonical.display(),
        canonical_home.display()
    )
}

#[cfg(target_os = "linux")]
fn set_group_readable_tree(root: &Path, gid: u32) -> Result<()> {
    let meta = std::fs::symlink_metadata(root)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    linux_identity::chown_one(root, &meta, 0, gid)?;
    if meta.is_dir() {
        linux_identity::set_mode(root, 0o750)?;
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            set_group_readable_tree(&entry.path(), gid)?;
        }
    } else if meta.is_file() {
        linux_identity::set_mode(root, 0o640)?;
    }
    Ok(())
}

/// Materialize a session environment on a persistent isolated Linux Operator without
/// creating any ephemeral `ocop-operator-*` user. Concurrent sessions share the
/// persistent user's fixed `RunAsIdentity` and `/home/<operator>`.
#[cfg(target_os = "linux")]
pub fn materialize_persistent(
    layout: &DirectoryLayout,
    config: &opencoder_core::Config,
    spec: &OperatorSpec,
    requested_cwd: Option<&str>,
) -> Result<OperatorEnvironment> {
    ensure!(
        spec.role == OperatorRole::Isolated,
        "materialize_persistent requires an isolated operator spec"
    );
    ensure!(spec.enabled, "operator '{}' is disabled", spec.name);
    if let Some(ref err) = spec.health_error {
        bail!("operator '{}' is unhealthy: {err}", spec.name);
    }
    validate_persistent_username(&spec.linux_username).map_err(|e| anyhow::anyhow!(e.message()))?;
    validate_persistent_home(&spec.home_dir).map_err(|e| anyhow::anyhow!(e.message()))?;

    let entry = os::passwd_entry(&spec.linux_username).ok_or_else(|| {
        anyhow::anyhow!(
            "persistent Linux account '{}' for operator '{}' does not exist on node",
            spec.linux_username,
            spec.id
        )
    })?;
    ensure!(
        entry.uid >= MIN_MANAGED_UID,
        "persistent account '{}' has system uid {} < {MIN_MANAGED_UID}",
        entry.username,
        entry.uid
    );
    if let Some(expected_uid) = spec.uid {
        ensure!(
            entry.uid == expected_uid,
            "operator '{}' uid drift: expected {expected_uid}, live {}",
            spec.id,
            entry.uid
        );
    }
    if let Some(expected_gid) = spec.gid {
        ensure!(
            entry.gid == expected_gid,
            "operator '{}' gid drift: expected {expected_gid}, live {}",
            spec.id,
            entry.gid
        );
    }
    ensure!(
        entry.home_dir == spec.home_dir,
        "operator '{}' home_dir drift: expected '{}', live '{}'",
        spec.id,
        spec.home_dir,
        entry.home_dir
    );
    let home = PathBuf::from(&entry.home_dir);
    let marker = os::read_managed_marker(&home)
        .map_err(|e| anyhow::anyhow!(e.message()))?
        .ok_or_else(|| {
            anyhow::anyhow!(
                "refusing to run on unmanaged Linux account '{}'",
                entry.username
            )
        })?;
    ensure!(
        marker.operator_id == spec.id && marker.linux_username == spec.linux_username,
        "Linux account '{}' is managed by operator '{}', not '{}'",
        entry.username,
        marker.operator_id,
        spec.id
    );

    let groups = linux_identity::lookup(&entry.username)
        .map(|info| info.groups)
        .unwrap_or_else(|| vec![entry.gid]);
    let run_as = opencoder_core::platform::RunAsIdentity {
        uid: entry.uid,
        gid: entry.gid,
        groups,
        username: Some(entry.username.clone()),
    };

    {
        let op_lock = bootstrap_lock(&spec.id);
        let _guard = op_lock.lock().unwrap_or_else(|e| e.into_inner());
        os::ensure_home_layout(&home, entry.uid, entry.gid)?;

        let tmp_dir = home.join("tmp");
        std::fs::create_dir_all(&tmp_dir)?;
        let tmp_meta = std::fs::symlink_metadata(&tmp_dir)?;
        linux_identity::chown_one(&tmp_dir, &tmp_meta, entry.uid, entry.gid)?;
        linux_identity::set_mode(&tmp_dir, 0o700)?;

        let snapshot = snapshot_path(&home);
        if !snapshot.is_file() {
            write_snapshot(&snapshot, &serde_json::to_string_pretty(config)?)?;
        }
        let snap_meta = std::fs::symlink_metadata(&snapshot)?;
        linux_identity::chown_one(&snapshot, &snap_meta, 0, entry.gid)?;
        linux_identity::set_mode(&snapshot, 0o440)?;
        validate_snapshot(&snapshot)?;

        crate::operations::operator_config::freeze_skills(layout, &home)?;
        let skills_dir = home.join(".opencoder").join("skills");
        if skills_dir.exists() {
            set_group_readable_tree(&skills_dir, entry.gid)?;
        }
    }

    let workspace = resolve_requested_cwd(&home, spec, requested_cwd)?;
    Ok(OperatorEnvironment {
        home,
        workspace,
        run_as: Some(run_as),
        kind: OperatorEnvKind::PersistentIsolated,
    })
}

#[cfg(not(target_os = "linux"))]
pub fn materialize_persistent(
    _layout: &DirectoryLayout,
    _config: &opencoder_core::Config,
    _spec: &OperatorSpec,
    _requested_cwd: Option<&str>,
) -> Result<OperatorEnvironment> {
    bail!("persistent Linux operator execution is only supported on Linux nodes")
}

/// Resolve a persisted v3 persistent-operator environment from journal annotations
/// and optional frozen `OperatorSpec`.
pub fn resolve_persistent(
    annotations: &Value,
    spec: Option<&OperatorSpec>,
) -> Result<OperatorEnvironment> {
    let home = annotations
        .get("operator_home")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| spec.map(|s| s.home_dir.as_str()).filter(|s| !s.is_empty()))
        .map(PathBuf::from)
        .context("persistent operator home missing from record")?;
    let workspace = annotations
        .get("operator_workspace")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("workspace"));
    ensure!(
        home.is_dir() && workspace.is_dir(),
        "persistent operator directories missing: home={}, workspace={}",
        home.display(),
        workspace.display()
    );
    validate_snapshot(&snapshot_path(&home))?;
    Ok(OperatorEnvironment {
        home,
        workspace,
        run_as: None,
        kind: OperatorEnvKind::PersistentIsolated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use opencoder_core::fleet::{EgressPolicy, PathGrant, PathGrantMode};

    fn sample_spec(home_dir: &str, grants: Vec<PathGrant>) -> OperatorSpec {
        OperatorSpec {
            id: "op-test-1".into(),
            node_id: "node04".into(),
            name: "alice".into(),
            role: OperatorRole::Isolated,
            linux_username: "op-alice".into(),
            uid: Some(1500),
            gid: Some(1500),
            home_dir: home_dir.into(),
            path_grants: grants,
            egress_policy: EgressPolicy::DenyAll,
            enabled: true,
            health_error: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn requested_cwd_allows_workspace_subdirs_and_granted_paths_and_rejects_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home-alice");
        let ws = home.join("workspace");
        let sub = ws.join("repo/src");
        let granted = dir.path().join("shared-data");
        let forbidden = dir.path().join("other-user");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&granted).unwrap();
        std::fs::create_dir_all(&forbidden).unwrap();

        let spec = sample_spec(
            "/home/op-alice",
            vec![PathGrant {
                path: granted.display().to_string(),
                mode: PathGrantMode::Ro,
            }],
        );

        assert_eq!(resolve_requested_cwd(&home, &spec, None).unwrap(), ws);
        assert_eq!(
            resolve_requested_cwd(&home, &spec, Some("repo/src")).unwrap(),
            sub.canonicalize().unwrap()
        );
        assert_eq!(
            resolve_requested_cwd(&home, &spec, Some(&granted.display().to_string())).unwrap(),
            granted.canonicalize().unwrap()
        );
        assert!(resolve_requested_cwd(&home, &spec, Some("../..")).is_err());
        assert!(
            resolve_requested_cwd(&home, &spec, Some(&forbidden.display().to_string())).is_err()
        );
        assert!(resolve_requested_cwd(&home, &spec, Some("/etc")).is_err());
    }
}

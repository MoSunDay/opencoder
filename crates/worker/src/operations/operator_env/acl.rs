//! Declarative POSIX ACL management for Operator extra path grants (`ro_paths` / `rw_paths`) (03-3).
//!
//! Uses Linux native `setfacl` to grant/revoke per-user filesystem access without
//! modifying base ownership or widening world permissions, failing closed if `setfacl`
//! is unavailable or if a grant targets sensitive system/node directories (including via symlink).

use super::persistent_user::PersistentUserError;
use opencoder_core::fleet::{is_forbidden_system_path, PathGrant, PathGrantMode};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

#[cfg(target_os = "linux")]
use super::linux_identity;
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;

/// Pure diff between a previous and desired `path_grants` slice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AclDiff {
    pub to_revoke: Vec<PathGrant>,
    pub to_apply: Vec<PathGrant>,
}

/// Normalize a path string by trimming redundant trailing slashes (keeping `"/"`).
pub fn normalize_grant_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Pure diff computation: grants present in `previous` but absent from `next` are
/// revoked; every grant in `next` is applied (handling both additions and `ro <-> rw` changes).
pub fn compute_acl_diff(previous: &[PathGrant], next: &[PathGrant]) -> AclDiff {
    let next_paths: BTreeSet<String> = next.iter().map(|g| normalize_grant_path(&g.path)).collect();
    let to_revoke = previous
        .iter()
        .filter(|g| !next_paths.contains(&normalize_grant_path(&g.path)))
        .cloned()
        .collect();
    AclDiff {
        to_revoke,
        to_apply: next.to_vec(),
    }
}

/// Pure path validation against traversal, system roots, `/home` root, and node data dirs.
pub fn validate_grant_path_pure(
    raw_path: &str,
    forbidden_roots: &[&Path],
) -> std::result::Result<PathBuf, PersistentUserError> {
    if raw_path.is_empty() || raw_path.contains('\0') || raw_path.len() > 1024 {
        return Err(PersistentUserError::BadRequest(format!(
            "invalid path_grant path: '{raw_path}'"
        )));
    }
    let path = Path::new(raw_path);
    if !path.is_absolute() {
        return Err(PersistentUserError::BadRequest(format!(
            "path_grant must be absolute: '{raw_path}'"
        )));
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(PersistentUserError::BadRequest(format!(
                "path_grant must not contain '..': '{raw_path}'"
            )));
        }
    }
    let norm = normalize_grant_path(raw_path);
    if is_forbidden_system_path(&norm) || norm == "/home" {
        return Err(PersistentUserError::BadRequest(format!(
            "path_grant cannot target sensitive system path '{norm}'"
        )));
    }
    let norm_path = Path::new(&norm);
    for &root in forbidden_roots {
        if root.as_os_str().is_empty() {
            continue;
        }
        if norm_path == root || norm_path.starts_with(root) || root.starts_with(norm_path) {
            return Err(PersistentUserError::BadRequest(format!(
                "path_grant '{norm}' overlaps forbidden node data directory '{}'",
                root.display()
            )));
        }
    }
    Ok(norm_path.to_path_buf())
}

/// Build the list of node-sensitive directories that can never be ACL-granted.
pub fn forbidden_node_roots(node_data_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if !node_data_dir.as_os_str().is_empty() {
        roots.push(
            node_data_dir
                .canonicalize()
                .unwrap_or_else(|_| node_data_dir.to_path_buf()),
        );
        if let Some(parent) = node_data_dir.parent() {
            for sibling in ["server-v2", "node-v2"] {
                let p = parent.join(sibling);
                if p.exists() {
                    roots.push(p.canonicalize().unwrap_or(p));
                }
            }
        }
    }
    roots
}

/// Resolve and validate a grant target on disk (canonicalizing symlinks first so a
/// symlink to `/etc` or `node_data_dir` cannot bypass validation).
pub fn validate_grant_target_on_disk(
    grant: &PathGrant,
    node_data_dir: &Path,
) -> std::result::Result<PathBuf, PersistentUserError> {
    let forbidden_owned = forbidden_node_roots(node_data_dir);
    let forbidden: Vec<&Path> = forbidden_owned.iter().map(PathBuf::as_path).collect();
    let parsed = validate_grant_path_pure(&grant.path, &forbidden)?;
    if !parsed.exists() {
        return Err(PersistentUserError::BadRequest(format!(
            "path_grant target does not exist: '{}'",
            parsed.display()
        )));
    }
    let canonical = parsed.canonicalize().map_err(|e| {
        PersistentUserError::BadRequest(format!(
            "cannot resolve path_grant '{}': {e}",
            parsed.display()
        ))
    })?;
    let canon_str = canonical.to_string_lossy();
    validate_grant_path_pure(&canon_str, &forbidden)?;
    // Refuse granting another managed Operator's home directory tree.
    if canonical
        .join(super::persistent_user::MANAGED_MARKER_FILE)
        .exists()
    {
        return Err(PersistentUserError::BadRequest(format!(
            "path_grant '{}' cannot target a managed Operator home directory",
            canonical.display()
        )));
    }
    Ok(canonical)
}

#[cfg(target_os = "linux")]
pub fn locate_setfacl() -> Option<PathBuf> {
    linux_identity::locate_binary("setfacl").or_else(|| {
        ["/usr/bin/setfacl", "/bin/setfacl"]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    })
}

#[cfg(not(target_os = "linux"))]
pub fn locate_setfacl() -> Option<PathBuf> {
    None
}

/// Collect parent directories above `target` that currently lack world-traverse (`o+x`)
/// and are safe to receive a traverse-only (`--x`) ACL so `<user>` can reach `target`.
#[cfg(target_os = "linux")]
fn private_traverse_ancestors(target: &Path, forbidden: &[PathBuf]) -> Vec<PathBuf> {
    let mut ancestors = Vec::new();
    let mut cur = target.parent();
    while let Some(dir) = cur {
        if dir == Path::new("/") {
            break;
        }
        let s = dir.to_string_lossy();
        if is_forbidden_system_path(&s) || forbidden.iter().any(|f| dir == f || dir.starts_with(f))
        {
            break;
        }
        if let Ok(meta) = std::fs::symlink_metadata(dir) {
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o001 == 0 {
                ancestors.push(dir.to_path_buf());
            }
        }
        cur = dir.parent();
    }
    ancestors
}

#[cfg(target_os = "linux")]
fn apply_one_grant(
    setfacl: &Path,
    username: &str,
    target: &Path,
    mode: PathGrantMode,
    forbidden: &[PathBuf],
) -> std::result::Result<(), PersistentUserError> {
    let target_str = target.to_string_lossy();
    let user_spec = match mode {
        PathGrantMode::Ro => format!("u:{username}:rX"),
        PathGrantMode::Rw => format!("u:{username}:rwX"),
    };
    let default_spec = format!("d:{user_spec}");
    let remove_default = format!("d:u:{username}");
    let traverse_spec = format!("u:{username}:--x");

    for ancestor in private_traverse_ancestors(target, forbidden) {
        let anc_str = ancestor.to_string_lossy();
        linux_identity::run(setfacl, &["-m", &traverse_spec, &anc_str])
            .map_err(PersistentUserError::Internal)?;
    }

    if target.is_dir() {
        // When downgrading Rw -> Ro, clear any stale default ACL first.
        let _ = linux_identity::run(setfacl, &["-R", "-x", &remove_default, &target_str]);
        linux_identity::run(setfacl, &["-R", "-m", &user_spec, &target_str])
            .map_err(PersistentUserError::Internal)?;
        linux_identity::run(setfacl, &["-R", "-m", &default_spec, &target_str])
            .map_err(PersistentUserError::Internal)?;
    } else {
        linux_identity::run(setfacl, &["-m", &user_spec, &target_str])
            .map_err(PersistentUserError::Internal)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn revoke_one_path(setfacl: &Path, username: &str, path: &Path) {
    if !path.exists() {
        return;
    }
    let path_str = path.to_string_lossy();
    let user_entry = format!("u:{username}");
    let default_entry = format!("d:u:{username}");
    if path.is_dir() {
        let _ = linux_identity::run(setfacl, &["-R", "-x", &user_entry, &path_str]);
        let _ = linux_identity::run(setfacl, &["-R", "-x", &default_entry, &path_str]);
    } else {
        let _ = linux_identity::run(setfacl, &["-x", &user_entry, &path_str]);
    }
}

/// Validate all desired `next` grants, require `setfacl` if any grants exist,
/// revoke removed grants + unused traverse ancestors, and apply all `next` grants.
#[cfg(target_os = "linux")]
pub fn reconcile_grants(
    username: &str,
    previous: &[PathGrant],
    next: &[PathGrant],
    node_data_dir: &Path,
) -> std::result::Result<(), PersistentUserError> {
    if previous.is_empty() && next.is_empty() {
        return Ok(());
    }
    let mut validated_next: Vec<(PathBuf, PathGrantMode)> = Vec::with_capacity(next.len());
    for grant in next {
        let canonical = validate_grant_target_on_disk(grant, node_data_dir)?;
        validated_next.push((canonical, grant.mode));
    }
    let setfacl = locate_setfacl().ok_or_else(|| {
        PersistentUserError::Internal(anyhow::anyhow!(
            "setfacl is not installed on node; cannot manage declarative path_grants"
        ))
    })?;
    let forbidden = forbidden_node_roots(node_data_dir);
    let diff = compute_acl_diff(previous, next);

    let desired_ancestors: BTreeSet<PathBuf> = validated_next
        .iter()
        .flat_map(|(p, _)| private_traverse_ancestors(p, &forbidden))
        .collect();
    let mut prev_ancestors: BTreeSet<PathBuf> = BTreeSet::new();
    for old in &diff.to_revoke {
        let p = Path::new(&old.path);
        let resolved = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        prev_ancestors.extend(private_traverse_ancestors(&resolved, &forbidden));
        revoke_one_path(&setfacl, username, &resolved);
    }
    let user_entry = format!("u:{username}");
    for anc in prev_ancestors.difference(&desired_ancestors) {
        if anc.exists() {
            let anc_str = anc.to_string_lossy();
            let _ = linux_identity::run(&setfacl, &["-x", &user_entry, &anc_str]);
        }
    }
    for (target, mode) in validated_next {
        apply_one_grant(&setfacl, username, &target, mode, &forbidden)?;
    }
    Ok(())
}

/// Revoke all previously granted ACLs for `username` (used on `operator_delete`).
#[cfg(target_os = "linux")]
pub fn revoke_all_grants(username: &str, grants: &[PathGrant], node_data_dir: &Path) {
    if grants.is_empty() {
        return;
    }
    let Some(setfacl) = locate_setfacl() else {
        return;
    };
    let forbidden = forbidden_node_roots(node_data_dir);
    let mut ancestors = BTreeSet::new();
    for grant in grants {
        let p = Path::new(&grant.path);
        let resolved = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        ancestors.extend(private_traverse_ancestors(&resolved, &forbidden));
        revoke_one_path(&setfacl, username, &resolved);
    }
    let user_entry = format!("u:{username}");
    for anc in ancestors {
        if anc.exists() {
            let anc_str = anc.to_string_lossy();
            let _ = linux_identity::run(&setfacl, &["-x", &user_entry, &anc_str]);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn reconcile_grants(
    _username: &str,
    previous: &[PathGrant],
    next: &[PathGrant],
    _node_data_dir: &Path,
) -> std::result::Result<(), PersistentUserError> {
    if previous.is_empty() && next.is_empty() {
        return Ok(());
    }
    Err(PersistentUserError::BadRequest(
        "POSIX ACL path_grants are only supported on Linux nodes".into(),
    ))
}

#[cfg(not(target_os = "linux"))]
pub fn revoke_all_grants(_username: &str, _grants: &[PathGrant], _node_data_dir: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_path_validation_rejects_system_roots_traversal_and_node_data_overlap() {
        let node_dir = Path::new("/var/lib/opencoder/node-v2");
        let forbidden = [node_dir];

        assert!(validate_grant_path_pure("/srv/shared/repo", &forbidden).is_ok());
        assert!(validate_grant_path_pure("/data/datasets/v1/", &forbidden).is_ok());

        for bad in [
            "",
            "relative/path",
            "/",
            "/etc",
            "/etc/ssh",
            "/root",
            "/root/opencoder",
            "/proc/1",
            "/sys/fs",
            "/home",
            "/srv/../etc",
            "/var/lib/opencoder/node-v2",
            "/var/lib/opencoder/node-v2/runtime.db",
            "/var/lib/opencoder", // ancestor of node-v2
        ] {
            assert!(
                validate_grant_path_pure(bad, &forbidden).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn compute_acl_diff_identifies_removed_and_kept_or_changed_grants() {
        let prev = vec![
            PathGrant {
                path: "/srv/ro-old/".into(),
                mode: PathGrantMode::Ro,
            },
            PathGrant {
                path: "/srv/shared".into(),
                mode: PathGrantMode::Rw,
            },
        ];
        let next = vec![
            PathGrant {
                path: "/srv/shared".into(),
                mode: PathGrantMode::Ro,
            },
            PathGrant {
                path: "/srv/new-rw".into(),
                mode: PathGrantMode::Rw,
            },
        ];
        let diff = compute_acl_diff(&prev, &next);
        assert_eq!(diff.to_revoke.len(), 1);
        assert_eq!(diff.to_revoke[0].path, "/srv/ro-old/");
        assert_eq!(diff.to_apply, next);
    }
}

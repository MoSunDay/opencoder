//! Host sensitive directory & cross-Operator DAC hardening (03-2).
//!
//! Ensures that on Linux nodes running as root:
//! - Node runtime data directories (`node-v2`, `server-v2`, `/root/.opencoder`, `/root`)
//!   are strictly `0700` (root-only, no group/other read or traverse bits);
//! - Managed `/home/<operator>` directories stay strictly `0700` with zero `g+r`/`o+r`
//!   leakage, and parent `/home` is audited against world-writable (`o+w`) misconfiguration.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

/// Tighten `path` to `0700` if it exists as a real (non-symlink) root-owned directory
/// with any group/other permission bits (`mode & 0o077 != 0`).
pub fn tighten_root_dir_0700(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != 0 {
        return;
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        if let Err(error) = fs::set_permissions(path, fs::Permissions::from_mode(0o700)) {
            tracing::warn!(
                path = %path.display(),
                old_mode = format!("{mode:04o}"),
                %error,
                "failed to tighten root sensitive directory to 0700"
            );
        } else {
            tracing::info!(
                path = %path.display(),
                old_mode = format!("{mode:04o}"),
                "hardened root sensitive directory to 0700"
            );
        }
    }
}

/// Harden node runtime data directories and `/root` at node startup (`Worker::open`).
pub fn harden_node_sensitive_paths(node_data_dir: &Path) {
    if super::node_uid() != 0 {
        return;
    }
    tighten_root_dir_0700(node_data_dir);
    if let Some(parent) = node_data_dir.parent() {
        let server_v2 = parent.join("server-v2");
        if server_v2.is_dir() {
            tighten_root_dir_0700(&server_v2);
        }
        let node_v2 = parent.join("node-v2");
        if node_v2.is_dir() {
            tighten_root_dir_0700(&node_v2);
        }
    }
    tighten_root_dir_0700(Path::new("/root"));
    tighten_root_dir_0700(Path::new("/root/.opencoder"));
    tighten_root_dir_0700(Path::new("/root/.local/share/opencoder"));
    audit_home_parent(Path::new("/home"));
}

/// Ensure a managed Operator's `/home/<operator>` directory has zero `g+rwx`/`o+rwx`
/// leakage (`0700`) and warn if its parent directory has dangerous world-write bits.
pub fn enforce_operator_home_0700(home_dir: &Path, expected_uid: u32) -> Result<(), String> {
    let meta =
        fs::symlink_metadata(home_dir).map_err(|e| format!("stat {}: {e}", home_dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("{} is not a real directory", home_dir.display()));
    }
    if meta.uid() != expected_uid {
        return Err(format!(
            "home {} owner uid {} != expected {expected_uid}",
            home_dir.display(),
            meta.uid()
        ));
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode != 0o700 {
        fs::set_permissions(home_dir, fs::Permissions::from_mode(0o700)).map_err(|e| {
            format!(
                "tighten {} from {:04o} to 0700 failed: {e}",
                home_dir.display(),
                mode
            )
        })?;
    }
    if let Some(parent) = home_dir.parent() {
        audit_home_parent(parent);
    }
    Ok(())
}

fn audit_home_parent(parent: &Path) {
    let Ok(meta) = fs::symlink_metadata(parent) else {
        return;
    };
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o002 != 0 {
        tracing::warn!(
            path = %parent.display(),
            mode = format!("{mode:04o}"),
            "operator home parent directory is world-writable (o+w)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tighten_root_dir_0700_strips_group_and_other_bits_when_root() {
        if super::super::node_uid() != 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let node_v2 = dir.path().join("node-v2");
        let server_v2 = dir.path().join("server-v2");
        fs::create_dir_all(&node_v2).unwrap();
        fs::create_dir_all(&server_v2).unwrap();
        fs::set_permissions(&node_v2, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&server_v2, fs::Permissions::from_mode(0o750)).unwrap();

        harden_node_sensitive_paths(&node_v2);

        let m_node = fs::symlink_metadata(&node_v2).unwrap().permissions().mode() & 0o777;
        let m_srv = fs::symlink_metadata(&server_v2)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(m_node, 0o700);
        assert_eq!(m_srv, 0o700);
    }

    #[test]
    fn enforce_operator_home_0700_re_tightens_leaked_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let op_home = dir.path().join("op-test");
        fs::create_dir_all(&op_home).unwrap();
        let uid = fs::symlink_metadata(&op_home).unwrap().uid();
        fs::set_permissions(&op_home, fs::Permissions::from_mode(0o755)).unwrap();
        enforce_operator_home_0700(&op_home, uid).unwrap();
        let mode = fs::symlink_metadata(&op_home).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}

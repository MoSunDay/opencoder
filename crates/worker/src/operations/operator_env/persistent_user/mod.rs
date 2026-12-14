//! Persistent Linux account lifecycle for the 1-user = 1-Operator isolation model (02-2).
//!
//! Creates dedicated non-system Linux users (`useradd -m -d /home/<user> -s /bin/bash -U <user>`),
//! stamps a root-owned `.opencoder-operator-managed` marker inside `/home/<user>`, and
//! strictly refuses to take over or delete unmanaged host accounts or system accounts (UID < 1000).

pub mod exec_env;
pub mod home_layout;
mod lifecycle;
#[cfg(target_os = "linux")]
pub mod os;
pub mod registry;

pub use lifecycle::{delete, provision, status, update};

use opencoder_core::fleet::{is_reserved_linux_username, validate_home_dir, OperatorRole};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

/// Root-owned marker stamped inside every managed Operator home directory.
pub const MANAGED_MARKER_FILE: &str = ".opencoder-operator-managed";
/// Minimum UID allowed for managed persistent Operator accounts.
pub const MIN_MANAGED_UID: u32 = 1000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagedMarker {
    pub version: u32,
    pub operator_id: String,
    pub node_id: String,
    pub linux_username: String,
    pub uid: u32,
    pub gid: u32,
    pub home_dir: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug)]
pub enum PersistentUserError {
    BadRequest(String),
    Forbidden(String),
    NotFound(String),
    Conflict(String),
    Internal(anyhow::Error),
}

impl PersistentUserError {
    pub fn status(&self) -> u16 {
        match self {
            Self::BadRequest(_) => 400,
            Self::Forbidden(_) => 403,
            Self::NotFound(_) => 404,
            Self::Conflict(_) => 409,
            Self::Internal(_) => 500,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::BadRequest(m) | Self::Forbidden(m) | Self::NotFound(m) | Self::Conflict(m) => {
                m.clone()
            }
            Self::Internal(err) => format!("{err:#}"),
        }
    }
}

/// Validate a persistent Operator Linux username:
/// `^[a-z][a-z0-9_-]{1,28}$`, non-reserved, and never colliding with ephemeral `ocop-*`.
pub fn validate_persistent_username(
    username: &str,
) -> std::result::Result<(), PersistentUserError> {
    let bytes = username.as_bytes();
    if !(2..=29).contains(&bytes.len()) {
        return Err(PersistentUserError::BadRequest(format!(
            "linux_username '{username}' must match ^[a-z][a-z0-9_-]{{1,28}}$"
        )));
    }
    if !bytes[0].is_ascii_lowercase()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
    {
        return Err(PersistentUserError::BadRequest(format!(
            "linux_username '{username}' must match ^[a-z][a-z0-9_-]{{1,28}}$"
        )));
    }
    if is_reserved_linux_username(username) {
        return Err(PersistentUserError::BadRequest(format!(
            "linux_username '{username}' is a reserved system account"
        )));
    }
    if username.starts_with("ocop-") {
        return Err(PersistentUserError::BadRequest(format!(
            "linux_username '{username}' uses the reserved ephemeral 'ocop-' prefix"
        )));
    }
    Ok(())
}

/// Validate that `home_dir` is a single direct child under `/home/<user>`.
pub fn validate_persistent_home(home_dir: &str) -> std::result::Result<(), PersistentUserError> {
    validate_home_dir(home_dir, OperatorRole::Isolated).map_err(PersistentUserError::BadRequest)?;
    let trimmed = home_dir.trim_end_matches('/');
    let comps: Vec<_> = Path::new(trimmed).components().collect();
    if comps.len() != 3
        || comps[0] != Component::RootDir
        || comps[1] != Component::Normal(std::ffi::OsStr::new("home"))
    {
        return Err(PersistentUserError::BadRequest(format!(
            "isolated operator home_dir must be a direct child /home/<name>: {home_dir}"
        )));
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProvisionResult {
    pub id: String,
    pub linux_username: String,
    pub uid: u32,
    pub gid: u32,
    pub home_dir: String,
    pub created: bool,
    pub health_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateResult {
    pub id: String,
    pub linux_username: String,
    pub uid: u32,
    pub gid: u32,
    pub home_dir: String,
    pub enabled: bool,
    pub health_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeleteResult {
    pub id: String,
    pub linux_username: String,
    pub deleted: bool,
    pub purged_home: bool,
    pub archived_home: Option<String>,
    pub terminated_processes: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn username_validator_enforces_whitelist_and_rejects_system_and_ephemeral_prefixes() {
        assert!(validate_persistent_username("op-alice").is_ok());
        assert!(validate_persistent_username("dev_01-team").is_ok());
        assert!(validate_persistent_username("a1").is_ok());

        for bad in [
            "",
            "a",
            "root",
            "daemon",
            "nobody",
            "sshd",
            "www-data",
            "ocop-operator-abc123",
            "Alice",
            "1user",
            "op.alice",
            "abcdefghijklmnopqrstuvwxyz0123",
        ] {
            assert!(
                validate_persistent_username(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn home_validator_requires_direct_child_under_home() {
        assert!(validate_persistent_home("/home/op-alice").is_ok());
        for bad in [
            "/",
            "/root",
            "/etc/op-alice",
            "/home",
            "/home/",
            "/home/a/b",
            "/home/../root",
            "/tmp/op-alice",
        ] {
            assert!(
                validate_persistent_home(bad).is_err(),
                "expected home '{bad}' to be rejected"
            );
        }
    }
}

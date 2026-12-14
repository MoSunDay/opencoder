//! Provision, update, delete, and live status probe operations for persistent Linux Operators.

use super::{
    validate_persistent_home, validate_persistent_username, DeleteResult, ManagedMarker,
    PersistentUserError, ProvisionResult, UpdateResult, MIN_MANAGED_UID,
};
use opencoder_core::fleet::{
    DeleteOperatorRequest, EbpfHealth, OperatorRole, OperatorSpec, UpdateOperatorRequest,
};
use serde_json::{json, Value};

#[cfg(target_os = "linux")]
use super::os;
#[cfg(target_os = "linux")]
use crate::operations::operator_env::linux_identity;
#[cfg(target_os = "linux")]
use std::path::Path;

#[cfg(target_os = "linux")]
fn verify_managed_account(
    username: &str,
    expected_operator_id: &str,
    action: &str,
) -> std::result::Result<(os::PasswdEntry, ManagedMarker), PersistentUserError> {
    let entry = os::passwd_entry(username).ok_or_else(|| {
        PersistentUserError::NotFound(format!(
            "managed Linux account '{username}' not found on node"
        ))
    })?;
    if entry.uid < MIN_MANAGED_UID {
        return Err(PersistentUserError::Forbidden(format!(
            "refusing to {action} system account '{}' (uid={} < {MIN_MANAGED_UID})",
            entry.username, entry.uid
        )));
    }
    let home_path = Path::new(&entry.home_dir);
    let Some(marker) = os::read_managed_marker(home_path)? else {
        return Err(PersistentUserError::Forbidden(format!(
            "refusing to {action} unmanaged Linux account '{}'",
            entry.username
        )));
    };
    if marker.operator_id != expected_operator_id || marker.linux_username != username {
        return Err(PersistentUserError::Conflict(format!(
            "Linux account '{}' is managed by operator '{}', not '{expected_operator_id}'",
            entry.username, marker.operator_id
        )));
    }
    Ok((entry, marker))
}

#[cfg(target_os = "linux")]
pub fn provision(spec: &OperatorSpec) -> std::result::Result<ProvisionResult, PersistentUserError> {
    if spec.role != OperatorRole::Isolated {
        return Err(PersistentUserError::BadRequest(
            "only isolated operators can be provisioned as persistent Linux users".into(),
        ));
    }
    spec.validate().map_err(PersistentUserError::BadRequest)?;
    validate_persistent_username(&spec.linux_username)?;
    validate_persistent_home(&spec.home_dir)?;
    linux_identity::ensure_capability().map_err(PersistentUserError::Internal)?;

    let _guard = linux_identity::account_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home_path = Path::new(&spec.home_dir);
    let now_ms = opencoder_core::message::now_ms();

    if os::passwd_entry(&spec.linux_username).is_some() {
        let (entry, mut marker) =
            verify_managed_account(&spec.linux_username, &spec.id, "take over")?;
        let existing_home = Path::new(&entry.home_dir);
        os::ensure_home_layout(existing_home, entry.uid, entry.gid)
            .map_err(PersistentUserError::Internal)?;
        marker.uid = entry.uid;
        marker.gid = entry.gid;
        marker.enabled = spec.enabled;
        marker.updated_at = now_ms;
        os::write_managed_marker(existing_home, &marker).map_err(PersistentUserError::Internal)?;
        return Ok(ProvisionResult {
            id: spec.id.clone(),
            linux_username: entry.username,
            uid: entry.uid,
            gid: entry.gid,
            home_dir: entry.home_dir,
            created: false,
            health_error: None,
        });
    }

    if home_path.exists() {
        let owned = os::read_managed_marker(home_path)?
            .is_some_and(|m| m.operator_id == spec.id && m.linux_username == spec.linux_username);
        if !owned {
            return Err(PersistentUserError::Conflict(format!(
                "refusing to adopt pre-existing unmanaged directory '{}'",
                home_path.display()
            )));
        }
    }

    let useradd = linux_identity::locate_binary("useradd").ok_or_else(|| {
        PersistentUserError::Internal(anyhow::anyhow!("useradd not found on PATH or sbin"))
    })?;
    let shell = if spec.enabled {
        os::default_shell()
    } else {
        os::nologin_shell()
    };
    linux_identity::run(
        &useradd,
        &[
            "-m",
            "-d",
            &spec.home_dir,
            "-s",
            shell,
            "-U",
            &spec.linux_username,
        ],
    )
    .map_err(PersistentUserError::Internal)?;

    let entry = os::passwd_entry(&spec.linux_username).ok_or_else(|| {
        PersistentUserError::Internal(anyhow::anyhow!(
            "useradd succeeded but '{}' is missing from /etc/passwd",
            spec.linux_username
        ))
    })?;
    if entry.uid < MIN_MANAGED_UID {
        return Err(PersistentUserError::Forbidden(format!(
            "provisioned account '{}' received uid {} < {MIN_MANAGED_UID}",
            entry.username, entry.uid
        )));
    }
    os::ensure_home_layout(home_path, entry.uid, entry.gid)
        .map_err(PersistentUserError::Internal)?;
    let marker = ManagedMarker {
        version: 1,
        operator_id: spec.id.clone(),
        node_id: spec.node_id.clone(),
        linux_username: spec.linux_username.clone(),
        uid: entry.uid,
        gid: entry.gid,
        home_dir: entry.home_dir.clone(),
        enabled: spec.enabled,
        created_at: now_ms,
        updated_at: now_ms,
    };
    os::write_managed_marker(home_path, &marker).map_err(PersistentUserError::Internal)?;

    Ok(ProvisionResult {
        id: spec.id.clone(),
        linux_username: entry.username,
        uid: entry.uid,
        gid: entry.gid,
        home_dir: entry.home_dir,
        created: true,
        health_error: None,
    })
}

#[cfg(target_os = "linux")]
pub fn update(
    req: &UpdateOperatorRequest,
) -> std::result::Result<UpdateResult, PersistentUserError> {
    let spec = &req.spec;
    if spec.role != OperatorRole::Isolated {
        return Err(PersistentUserError::BadRequest(
            "built-in root operator cannot be modified".into(),
        ));
    }
    spec.validate().map_err(PersistentUserError::BadRequest)?;
    validate_persistent_username(&spec.linux_username)?;
    validate_persistent_home(&spec.home_dir)?;
    linux_identity::ensure_capability().map_err(PersistentUserError::Internal)?;

    let _guard = linux_identity::account_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (entry, mut marker) = verify_managed_account(&spec.linux_username, &spec.id, "modify")?;
    let home_path = Path::new(&entry.home_dir);

    if let Some(usermod) = linux_identity::locate_binary("usermod") {
        let target_shell = if spec.enabled {
            os::default_shell()
        } else {
            os::nologin_shell()
        };
        if entry.shell != target_shell {
            linux_identity::run(&usermod, &["-s", target_shell, &spec.linux_username])
                .map_err(PersistentUserError::Internal)?;
        }
    }

    os::ensure_home_layout(home_path, entry.uid, entry.gid)
        .map_err(PersistentUserError::Internal)?;
    marker.uid = entry.uid;
    marker.gid = entry.gid;
    marker.enabled = spec.enabled;
    marker.updated_at = opencoder_core::message::now_ms();
    os::write_managed_marker(home_path, &marker).map_err(PersistentUserError::Internal)?;

    Ok(UpdateResult {
        id: spec.id.clone(),
        linux_username: entry.username,
        uid: entry.uid,
        gid: entry.gid,
        home_dir: entry.home_dir,
        enabled: spec.enabled,
        health_error: None,
    })
}

#[cfg(target_os = "linux")]
pub fn delete(
    req: &DeleteOperatorRequest,
) -> std::result::Result<DeleteResult, PersistentUserError> {
    validate_persistent_username(&req.linux_username)?;
    validate_persistent_home(&req.home_dir)?;
    linux_identity::ensure_capability().map_err(PersistentUserError::Internal)?;

    let _guard = linux_identity::account_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let now_ms = opencoder_core::message::now_ms();

    if os::passwd_entry(&req.linux_username).is_none() {
        let home_path = Path::new(&req.home_dir);
        let mut archived_home = None;
        if home_path.exists() {
            if let Some(marker) = os::read_managed_marker(home_path)? {
                if marker.operator_id == req.id && marker.linux_username == req.linux_username {
                    if req.purge_home {
                        os::remove_managed_home(home_path)
                            .map_err(PersistentUserError::Internal)?;
                    } else if let Some(archived) = os::archive_home_dir(home_path, now_ms)
                        .map_err(PersistentUserError::Internal)?
                    {
                        archived_home = Some(archived.display().to_string());
                    }
                }
            }
        }
        return Ok(DeleteResult {
            id: req.id.clone(),
            linux_username: req.linux_username.clone(),
            deleted: false,
            purged_home: req.purge_home,
            archived_home,
            terminated_processes: 0,
        });
    }

    let (entry, _marker) = verify_managed_account(&req.linux_username, &req.id, "delete")?;
    let home_path = Path::new(&entry.home_dir);
    let terminated =
        os::terminate_uid_processes(entry.uid).map_err(PersistentUserError::Internal)?;
    let userdel = linux_identity::locate_binary("userdel").ok_or_else(|| {
        PersistentUserError::Internal(anyhow::anyhow!("userdel not found on PATH or sbin"))
    })?;

    if req.purge_home {
        linux_identity::run(&userdel, &["-r", &entry.username])
            .map_err(PersistentUserError::Internal)?;
        if home_path.exists() {
            os::remove_managed_home(home_path).map_err(PersistentUserError::Internal)?;
        }
        Ok(DeleteResult {
            id: req.id.clone(),
            linux_username: entry.username,
            deleted: true,
            purged_home: true,
            archived_home: None,
            terminated_processes: terminated,
        })
    } else {
        linux_identity::run(&userdel, &[&entry.username]).map_err(PersistentUserError::Internal)?;
        let archived_home = os::archive_home_dir(home_path, now_ms)
            .map_err(PersistentUserError::Internal)?
            .map(|p| p.display().to_string());
        Ok(DeleteResult {
            id: req.id.clone(),
            linux_username: entry.username,
            deleted: true,
            purged_home: false,
            archived_home,
            terminated_processes: terminated,
        })
    }
}

#[cfg(target_os = "linux")]
pub fn status(
    node_id: &str,
    id: &str,
    linux_username: &str,
    expected_uid: Option<u32>,
    home_dir: &str,
) -> Value {
    let entry = (!linux_username.is_empty())
        .then(|| os::passwd_entry(linux_username))
        .flatten();
    let effective_home = entry
        .as_ref()
        .map(|e| e.home_dir.as_str())
        .filter(|h| !h.is_empty())
        .unwrap_or(home_dir);
    let home_path = Path::new(effective_home);
    let home_exists = !effective_home.is_empty() && home_path.is_dir();
    let marker_res = if home_exists {
        os::read_managed_marker(home_path)
    } else {
        Ok(None)
    };
    let mut drift: Vec<String> = Vec::new();
    if entry.is_none() {
        drift.push(format!("linux account '{linux_username}' missing"));
    }
    if let Some(ref e) = entry {
        if let Some(exp) = expected_uid {
            if e.uid != exp {
                drift.push(format!("uid drift: expected {exp}, actual {}", e.uid));
            }
        }
        if !home_dir.is_empty() && e.home_dir != home_dir {
            drift.push(format!(
                "home_dir drift: expected {home_dir}, actual {}",
                e.home_dir
            ));
        }
    }
    if !home_exists {
        drift.push(format!("home directory '{effective_home}' missing"));
    }
    let (managed, enabled) = match &marker_res {
        Ok(Some(m)) => (
            m.operator_id == id && m.linux_username == linux_username,
            Some(m.enabled),
        ),
        Ok(None) => (false, None),
        Err(err) => {
            drift.push(err.message());
            (false, None)
        }
    };
    if entry.is_some() && !managed {
        drift.push("managed marker missing or mismatched".into());
    }
    let health_error = (!drift.is_empty()).then(|| drift.join("; "));
    json!({
        "id": id,
        "node_id": node_id,
        "role": "isolated",
        "linux_username": linux_username,
        "exists": entry.is_some(),
        "managed": managed,
        "enabled": enabled,
        "uid": entry.as_ref().map(|e| e.uid),
        "gid": entry.as_ref().map(|e| e.gid),
        "shell": entry.as_ref().map(|e| e.shell.as_str()),
        "home_dir": effective_home,
        "home_exists": home_exists,
        "home_mode": os::dir_mode(home_path).map(|m| format!("{m:04o}")),
        "ebpf_health": EbpfHealth::default(),
        "health_error": health_error,
    })
}

#[cfg(not(target_os = "linux"))]
pub fn provision(
    _spec: &OperatorSpec,
) -> std::result::Result<ProvisionResult, PersistentUserError> {
    Err(PersistentUserError::BadRequest(
        "persistent Linux operator provisioning is only supported on Linux nodes".into(),
    ))
}

#[cfg(not(target_os = "linux"))]
pub fn update(
    _req: &UpdateOperatorRequest,
) -> std::result::Result<UpdateResult, PersistentUserError> {
    Err(PersistentUserError::BadRequest(
        "persistent Linux operator updates are only supported on Linux nodes".into(),
    ))
}

#[cfg(not(target_os = "linux"))]
pub fn delete(
    _req: &DeleteOperatorRequest,
) -> std::result::Result<DeleteResult, PersistentUserError> {
    Err(PersistentUserError::BadRequest(
        "persistent Linux operator deletion is only supported on Linux nodes".into(),
    ))
}

#[cfg(not(target_os = "linux"))]
pub fn status(
    node_id: &str,
    id: &str,
    linux_username: &str,
    _expected_uid: Option<u32>,
    home_dir: &str,
) -> Value {
    json!({
        "id": id,
        "node_id": node_id,
        "role": "isolated",
        "linux_username": linux_username,
        "exists": false,
        "managed": false,
        "home_dir": home_dir,
        "home_exists": false,
        "ebpf_health": EbpfHealth::default(),
        "health_error": "persistent Linux operator isolation is only supported on Linux",
    })
}

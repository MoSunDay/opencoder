//! Low-level Linux OS helpers for persistent Operator accounts:
//! `/etc/passwd` lookup, managed marker I/O (symlink-safe), `/proc` orphan
//! process termination, and archive directory handoff.

use super::{ManagedMarker, PersistentUserError, MANAGED_MARKER_FILE};
use crate::operations::operator_env::linux_identity::{self, locate_binary};
use anyhow::{anyhow, Context, Result};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswdEntry {
    pub username: String,
    pub uid: u32,
    pub gid: u32,
    pub home_dir: String,
    pub shell: String,
}

/// Look up a live `/etc/passwd` entry via `getent passwd <username>`.
pub fn passwd_entry(username: &str) -> Option<PasswdEntry> {
    let getent = locate_binary("getent")?;
    let line = linux_identity::run(&getent, &["passwd", username]).ok()?;
    let parts: Vec<&str> = line.split(':').collect();
    if parts.len() < 7 {
        return None;
    }
    Some(PasswdEntry {
        username: parts[0].to_owned(),
        uid: parts[2].parse().ok()?,
        gid: parts[3].parse().ok()?,
        home_dir: parts[5].to_owned(),
        shell: parts[6].to_owned(),
    })
}

pub fn default_shell() -> &'static str {
    if Path::new("/bin/bash").is_file() {
        "/bin/bash"
    } else {
        "/bin/sh"
    }
}

pub fn nologin_shell() -> &'static str {
    for candidate in ["/usr/sbin/nologin", "/sbin/nologin", "/bin/false"] {
        if Path::new(candidate).is_file() {
            return candidate;
        }
    }
    "/bin/false"
}

pub fn marker_path(home_dir: &Path) -> PathBuf {
    home_dir.join(MANAGED_MARKER_FILE)
}

/// Read and verify the root-owned regular marker file inside `home_dir`.
/// Refuses symlinks and non-root-owned files to prevent forgery.
pub fn read_managed_marker(home_dir: &Path) -> std::result::Result<Option<ManagedMarker>, PersistentUserError> {
    let path = marker_path(home_dir);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(PersistentUserError::Internal(err.into())),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(PersistentUserError::Forbidden(format!(
            "managed marker {} is not a regular file",
            path.display()
        )));
    }
    if meta.uid() != 0 {
        return Err(PersistentUserError::Forbidden(format!(
            "managed marker {} is not owned by root (uid={})",
            path.display(),
            meta.uid()
        )));
    }
    let raw = fs::read_to_string(&path).map_err(|e| PersistentUserError::Internal(e.into()))?;
    let marker: ManagedMarker = serde_json::from_str(&raw).map_err(|e| {
        PersistentUserError::Forbidden(format!(
            "managed marker {} is corrupt: {e}",
            path.display()
        ))
    })?;
    Ok(Some(marker))
}

/// Atomically write the root-owned `0644` managed marker file inside `home_dir`.
pub fn write_managed_marker(home_dir: &Path, marker: &ManagedMarker) -> Result<()> {
    let path = marker_path(home_dir);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Err(anyhow!(
                "refusing to overwrite symlinked managed marker {}",
                path.display()
            ));
        }
    }
    let tmp = home_dir.join(format!("{MANAGED_MARKER_FILE}.{}.tmp", ulid::Ulid::new()));
    let body = serde_json::to_string_pretty(marker)?;
    {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .with_context(|| format!("create {}", tmp.display()))?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
    }
    let meta = fs::symlink_metadata(&tmp)?;
    linux_identity::chown_one(&tmp, &meta, 0, 0)?;
    linux_identity::set_mode(&tmp, 0o644)?;
    fs::rename(&tmp, &path).with_context(|| format!("publish {}", path.display()))?;
    Ok(())
}

/// Ensure minimum persistent directory skeleton under `home_dir`:
/// - `home_dir`: `uid:gid 0700`
/// - `home_dir/workspace`: `uid:gid 0700`
/// - `home_dir/tmp`: `uid:gid 0700`
/// - `home_dir/.opencoder`: `0:gid 0550`
/// - `home_dir/.opencoder/user-skills`: `uid:gid 0700`
pub fn ensure_home_layout(home_dir: &Path, uid: u32, gid: u32) -> Result<()> {
    fs::create_dir_all(home_dir).with_context(|| format!("create {}", home_dir.display()))?;
    let home_meta = fs::symlink_metadata(home_dir)?;
    anyhow::ensure!(
        home_meta.is_dir() && !home_meta.file_type().is_symlink(),
        "operator home {} must be a real directory",
        home_dir.display()
    );
    linux_identity::chown_one(home_dir, &home_meta, uid, gid)?;
    linux_identity::set_mode(home_dir, 0o700)?;

    for sub in ["workspace", "tmp"] {
        let dir = home_dir.join(sub);
        fs::create_dir_all(&dir)?;
        let meta = fs::symlink_metadata(&dir)?;
        anyhow::ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "operator directory {} must be a real directory",
            dir.display()
        );
        linux_identity::chown_one(&dir, &meta, uid, gid)?;
        linux_identity::set_mode(&dir, 0o700)?;
    }

    let opencoder_dir = home_dir.join(".opencoder");
    fs::create_dir_all(&opencoder_dir)?;
    let oc_meta = fs::symlink_metadata(&opencoder_dir)?;
    anyhow::ensure!(
        oc_meta.is_dir() && !oc_meta.file_type().is_symlink(),
        "operator .opencoder {} must be a real directory",
        opencoder_dir.display()
    );
    linux_identity::chown_one(&opencoder_dir, &oc_meta, 0, gid)?;
    linux_identity::set_mode(&opencoder_dir, 0o750)?;

    let user_skills = opencoder_dir.join("user-skills");
    fs::create_dir_all(&user_skills)?;
    let us_meta = fs::symlink_metadata(&user_skills)?;
    anyhow::ensure!(
        us_meta.is_dir() && !us_meta.file_type().is_symlink(),
        "operator user-skills {} must be a real directory",
        user_skills.display()
    );
    linux_identity::chown_one(&user_skills, &us_meta, uid, gid)?;
    linux_identity::set_mode(&user_skills, 0o700)?;

    linux_identity::set_mode(&opencoder_dir, 0o550)?;
    Ok(())
}

/// Find all live Linux PIDs running with real or effective UID equal to `target_uid`.
pub fn pids_for_uid(target_uid: u32) -> Vec<i32> {
    let self_pid = std::process::id() as i32;
    let mut pids = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(pid) = name.parse::<i32>() else {
            continue;
        };
        if pid <= 1 || pid == self_pid {
            continue;
        }
        let Ok(status) = fs::read_to_string(entry.path().join("status")) else {
            continue;
        };
        if let Some(line) = status.lines().find(|l| l.starts_with("Uid:")) {
            let mut cols = line.split_whitespace().skip(1);
            let ruid = cols.next().and_then(|v| v.parse::<u32>().ok());
            let euid = cols.next().and_then(|v| v.parse::<u32>().ok());
            if ruid == Some(target_uid) || euid == Some(target_uid) {
                pids.push(pid);
            }
        }
    }
    pids
}

/// Terminate all orphan processes belonging to `target_uid` (`SIGTERM` -> grace -> `SIGKILL`).
/// Never touches UID < 1000.
pub fn terminate_uid_processes(target_uid: u32) -> Result<usize> {
    anyhow::ensure!(
        target_uid >= super::MIN_MANAGED_UID,
        "refusing to terminate processes for system uid {target_uid}"
    );
    let initial = pids_for_uid(target_uid);
    if initial.is_empty() {
        return Ok(0);
    }
    let count = initial.len();
    for pid in &initial {
        unsafe {
            libc::kill(*pid, libc::SIGTERM);
        }
    }
    let reap_children = |pids: &[i32]| {
        for pid in pids {
            unsafe {
                libc::waitpid(*pid, std::ptr::null_mut(), libc::WNOHANG);
            }
        }
    };
    let term_deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < term_deadline {
        reap_children(&initial);
        if pids_for_uid(target_uid).is_empty() {
            return Ok(count);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let stubborn = pids_for_uid(target_uid);
    for pid in &stubborn {
        unsafe {
            libc::kill(*pid, libc::SIGKILL);
        }
    }
    let kill_deadline = Instant::now() + Duration::from_millis(1000);
    while Instant::now() < kill_deadline {
        reap_children(&stubborn);
        if pids_for_uid(target_uid).is_empty() {
            return Ok(count);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let remaining = pids_for_uid(target_uid);
    anyhow::ensure!(
        remaining.is_empty(),
        "orphan processes for uid {target_uid} refused to exit: {remaining:?}"
    );
    Ok(count)
}

/// Archive an operator's home directory without destroying data (`purge_home = false`):
/// moves `/home/<user>` to `/home/<user>.archived-<ts>` and secures it `root:root 0700`.
pub fn archive_home_dir(home_dir: &Path, now_ms: i64) -> Result<Option<PathBuf>> {
    if !home_dir.exists() {
        return Ok(None);
    }
    let file_name = home_dir
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid home_dir basename")?;
    let parent = home_dir.parent().context("home_dir has no parent")?;
    let mut archive = parent.join(format!("{file_name}.archived-{now_ms}"));
    if archive.exists() {
        archive = parent.join(format!("{file_name}.archived-{now_ms}-{}", ulid::Ulid::new()));
    }
    fs::rename(home_dir, &archive)
        .with_context(|| format!("archive {} -> {}", home_dir.display(), archive.display()))?;
    let meta = fs::symlink_metadata(&archive)?;
    linux_identity::chown_one(&archive, &meta, 0, 0)?;
    linux_identity::set_mode(&archive, 0o700)?;
    Ok(Some(archive))
}

/// Remove a managed home directory cleanly when `purge_home = true`.
pub fn remove_managed_home(home_dir: &Path) -> Result<()> {
    if !home_dir.exists() {
        return Ok(());
    }
    let meta = fs::symlink_metadata(home_dir)?;
    anyhow::ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "refusing to remove non-directory {}",
        home_dir.display()
    );
    fs::remove_dir_all(home_dir)
        .with_context(|| format!("remove {}", home_dir.display()))?;
    Ok(())
}

/// Check whether `path` has permissions set as expected for diagnostics.
pub fn dir_mode(path: &Path) -> Option<u32> {
    fs::symlink_metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}

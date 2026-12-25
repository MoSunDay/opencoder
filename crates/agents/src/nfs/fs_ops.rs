//! Synchronous filesystem operations executed on Tokio's blocking pool for
//! [`super::ReadOnlyAgentsFs`]. Keeping every `std::fs` syscall off async
//! worker threads prevents slow disks or concurrent NFS traffic from starving
//! heartbeats and control RPCs.

use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use nfsserve::fs_util::metadata_to_fattr3;
use nfsserve::nfs::{fattr3, fileid3, nfspath3, nfsstat3, nfsstring};
use nfsserve::vfs::{DirEntry, ReadDirResult};

use super::{path_id, register, rel_bytes, MAX_READ};

/// `symlink_metadata` of `root/rel` — missing ⇒ `NFS3ERR_NOENT`. Symlink
/// metadata (not followed) so dangling links still getattr/readlink.
pub(super) fn stat(root: &Path, rel: &Path) -> Result<std::fs::Metadata, nfsstat3> {
    let mut parent = root.to_path_buf();
    for part in rel.parent().unwrap_or(Path::new("")).components() {
        parent.push(part);
        if std::fs::symlink_metadata(&parent)
            .map_err(fs_error)?
            .file_type()
            .is_symlink()
        {
            return Err(nfsstat3::NFS3ERR_ACCES);
        }
    }
    std::fs::symlink_metadata(root.join(rel)).map_err(fs_error)
}

pub(super) fn fs_error(error: std::io::Error) -> nfsstat3 {
    match error.kind() {
        std::io::ErrorKind::NotFound => nfsstat3::NFS3ERR_NOENT,
        std::io::ErrorKind::PermissionDenied => nfsstat3::NFS3ERR_ACCES,
        _ => nfsstat3::NFS3ERR_IO,
    }
}

pub(super) fn collect_names<T>(
    entries: impl Iterator<Item = std::io::Result<T>>,
) -> Result<Vec<T>, nfsstat3> {
    entries
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(fs_error)
}

pub(super) fn lookup_sync(
    root: &Path,
    ids: &Arc<RwLock<HashMap<fileid3, PathBuf>>>,
    dir: &Path,
    component: &Path,
) -> Result<fileid3, nfsstat3> {
    if !stat(root, dir)?.is_dir() {
        return Err(nfsstat3::NFS3ERR_NOTDIR);
    }
    let rel = dir.join(component);
    stat(root, &rel)?;
    Ok(register(ids, &rel))
}

pub(super) fn getattr_sync(root: &Path, id: fileid3, rel: &Path) -> Result<fattr3, nfsstat3> {
    Ok(metadata_to_fattr3(id, &stat(root, rel)?))
}

pub(super) fn read_sync(
    root: &Path,
    rel: &Path,
    offset: u64,
    count: u32,
) -> Result<(Vec<u8>, bool), nfsstat3> {
    let meta = stat(root, rel)?;
    if meta.is_dir() {
        return Err(nfsstat3::NFS3ERR_ISDIR);
    }
    if !meta.is_file() {
        return Err(nfsstat3::NFS3ERR_ACCES);
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    let mut file = options
        .open(root.join(rel))
        .map_err(|_| nfsstat3::NFS3ERR_IO)?;
    let metadata = file.metadata().map_err(|_| nfsstat3::NFS3ERR_IO)?;
    if !metadata.is_file() || opencoder_core::platform::fs::is_link(&metadata) {
        return Err(nfsstat3::NFS3ERR_ACCES);
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| nfsstat3::NFS3ERR_IO)?;
    let mut buf = vec![0u8; (count as usize).min(MAX_READ)];
    let n = file.read(&mut buf).map_err(|_| nfsstat3::NFS3ERR_IO)?;
    buf.truncate(n);
    let eof = offset.saturating_add(n as u64) >= metadata.len();
    Ok((buf, eof))
}

pub(super) fn readlink_sync(root: &Path, rel: &Path) -> Result<nfspath3, nfsstat3> {
    if !stat(root, rel)?.is_symlink() {
        return Err(nfsstat3::NFS3ERR_INVAL);
    }
    let target = std::fs::read_link(root.join(rel)).map_err(|_| nfsstat3::NFS3ERR_IO)?;
    Ok(nfsstring(rel_bytes(&target)))
}

pub(super) fn readdir_sync(
    root: &Path,
    ids: &Arc<RwLock<HashMap<fileid3, PathBuf>>>,
    rel: &Path,
    start_after: fileid3,
    max_entries: usize,
) -> Result<ReadDirResult, nfsstat3> {
    if !stat(root, rel)?.is_dir() {
        return Err(nfsstat3::NFS3ERR_NOTDIR);
    }
    // Deterministic order: sort by name so readdir cookies stay stable.
    let mut names: Vec<(PathBuf, fileid3)> =
        collect_names(std::fs::read_dir(root.join(rel)).map_err(fs_error)?)?
            .into_iter()
            .map(|e| PathBuf::from(e.file_name().to_string_lossy().into_owned()))
            .map(|n| {
                let id = path_id(&rel.join(&n));
                (n, id)
            })
            .collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));

    // Unknown cookie (or 0): restart from the top rather than
    // erroring — clients resync from a fresh listing.
    let skip = names
        .iter()
        .position(|(_, id)| *id == start_after)
        .map_or(0, |pos| pos + 1);
    let mut entries = Vec::new();
    for (name, id) in &names[skip.min(names.len())..] {
        if entries.len() >= max_entries.max(1) {
            break;
        }
        let child = rel.join(name);
        let attr = metadata_to_fattr3(*id, &stat(root, &child)?);
        register(ids, &child);
        entries.push(DirEntry {
            fileid: *id,
            name: nfsstring(rel_bytes(name)),
            attr,
        });
    }
    let end = skip.min(names.len()) + entries.len() >= names.len();
    Ok(ReadDirResult { entries, end })
}

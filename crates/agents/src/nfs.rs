//! Read-only NFSv3 [`NFSFileSystem`] over the agents root.
//!
//! The export is a *plain directory tree* (`<root>/prompts|skills|tools|
//! memory/<name>/v{n}/…` plus per-agent `meta.json` dirs), so the VFS maps
//! NFS objects 1:1 onto real paths:
//!
//! - **fileid ↔ path**: `fileid3` is a stable FNV-1a hash of the canonical
//!   *relative* path; the opaque NFS file handle carries the relative path
//!   bytes for short paths, or a digest for long paths. A tiny id→path
//!   registry is the only state — integration glue required because the
//!   `NFSFileSystem` trait exchanges opaque `u64` ids in both directions.
//!   Unknown long handles return STALE without filesystem access; after an
//!   export restart clients must LOOKUP those paths again.
//! - **traversal rejection at the FS layer**: handle/lookup names must be a
//!   single canonical UTF-8 component — `..`, `.`, absolute paths, embedded
//!   separators, NUL and non-UTF8 are rejected before any `join`.
//! - **read-only**: every mutating op returns [`nfsstat3::NFS3ERR_ROFS`],
//!   whatever the trait-level capability says; missing paths are
//!   `NFS3ERR_NOENT`.
//! - **async non-blocking**: every filesystem syscall executes on Tokio's
//!   blocking pool (`spawn_blocking`) via [`fs_ops`] so async workers stay free.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use nfsserve::nfs::{fattr3, fileid3, filename3, nfs_fh3, nfspath3, nfsstat3, sattr3};
use nfsserve::vfs::{NFSFileSystem, ReadDirResult, VFSCapabilities};

pub(crate) mod acl;
mod fs_ops;
mod handles;

/// Payload budget for the relative path inside a file handle. NFSv3 caps
/// handles at 64 bytes (`FHSIZE3`); we stay under it so real clients never
/// see an oversized handle.
const MAX_FH_PATH: usize = 60;

/// Upper bound on a single READ reply (matches nfsserve's advertised
/// `rtmax`/`rtpref` of 1 MiB) so a hostile `count` can't force a huge alloc.
pub(super) const MAX_READ: usize = 1024 * 1024;

/// The exported tree: absolute root + the id→path glue registry.
#[derive(Clone)]
pub struct ReadOnlyAgentsFs {
    root: PathBuf,
    ids: Arc<RwLock<HashMap<fileid3, PathBuf>>>,
}

impl ReadOnlyAgentsFs {
    pub(crate) fn local_acl_path(&self, id: fileid3) -> Result<PathBuf, nfsstat3> {
        let relative = path_of(&self.ids, id)?;
        let metadata = fs_ops::stat(&self.root, &relative)?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(nfsstat3::NFS3ERR_INVAL);
        }
        Ok(self.root.join(relative))
    }
}

/// Build an exporter for `root`. The root is not validated here — spawn
/// (`serve::spawn_nfs_server`) rejects missing/non-dir roots.
pub fn agents_fs(root: PathBuf) -> ReadOnlyAgentsFs {
    ReadOnlyAgentsFs {
        root,
        ids: Arc::new(RwLock::new(HashMap::new())),
    }
}

/// FNV-1a 64 over the canonical relative path. `0` is a reserved fileid,
/// so it is mapped to `1` (FNV never yields 0 in practice anyway).
pub(super) fn path_id(rel: &Path) -> fileid3 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in rel.to_string_lossy().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if h == 0 {
        1
    } else {
        h
    }
}

/// Canonical relative-path bytes. The root (`""`) is encoded as `"/"`:
/// a zero-length opaque handle is illegal for real clients (the Linux
/// kernel fails the mount with `EBADHANDLE`=521). `rel_from_handle`
/// decodes both `"/"` and `""` back to the root.
pub(super) fn rel_bytes(rel: &Path) -> Vec<u8> {
    let s = rel.to_string_lossy();
    if s.is_empty() {
        b"/".to_vec()
    } else {
        s.into_owned().into_bytes()
    }
}

/// Decode opaque file-handle payload into a canonical relative path.
/// The root's handle is exactly `"/"` — a zero-length opaque handle is
/// illegal for real clients (the Linux kernel fails the mount with
/// `EBADHANDLE`=521). Rejects oversized, non-UTF8, NUL-containing,
/// absolute and non-canonical (`.`/`..`/empty component) payloads —
/// traversal dies here.
fn rel_from_handle(data: &[u8]) -> Result<PathBuf, nfsstat3> {
    let bad = nfsstat3::NFS3ERR_BADHANDLE;
    if data == b"/" {
        return Ok(PathBuf::new());
    }
    if data.len() > MAX_FH_PATH || data.contains(&0) {
        return Err(bad);
    }
    let s = std::str::from_utf8(data).map_err(|_| bad)?;
    if s.is_empty() {
        return Ok(PathBuf::new());
    }
    if s.starts_with('/') {
        return Err(bad);
    }
    if s.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
        return Err(bad);
    }
    Ok(PathBuf::from(s))
}

/// Validate a LOOKUP filename: one canonical UTF-8 component. `..`,
/// separators, NUL, non-UTF8 and empty names are `NFS3ERR_NOENT` — rejected
/// before any filesystem access.
fn lookup_component(name: &filename3) -> Result<PathBuf, nfsstat3> {
    let noent = nfsstat3::NFS3ERR_NOENT;
    let s = std::str::from_utf8(name.as_ref()).map_err(|_| noent)?;
    if s.is_empty() || s == "." || s == ".." || s.contains('/') || s.contains('\0') {
        return Err(noent);
    }
    Ok(PathBuf::from(s))
}

/// Register (or refresh) `rel` in the id→path registry, returning its id.
pub(super) fn register(ids: &RwLock<HashMap<fileid3, PathBuf>>, rel: &Path) -> fileid3 {
    let id = path_id(rel);
    ids.write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, rel.to_path_buf());
    id
}

/// Reverse lookup: id → relative path. Unknown ids are stale handles.
fn path_of(ids: &RwLock<HashMap<fileid3, PathBuf>>, id: fileid3) -> Result<PathBuf, nfsstat3> {
    ids.read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned()
        .ok_or(nfsstat3::NFS3ERR_STALE)
}

async fn run_blocking<T: Send + 'static>(
    op: impl FnOnce() -> Result<T, nfsstat3> + Send + 'static,
) -> Result<T, nfsstat3> {
    tokio::task::spawn_blocking(op)
        .await
        .map_err(|_| nfsstat3::NFS3ERR_IO)?
}

#[async_trait]
impl NFSFileSystem for ReadOnlyAgentsFs {
    fn capabilities(&self) -> VFSCapabilities {
        VFSCapabilities::ReadOnly
    }

    fn root_dir(&self) -> fileid3 {
        register(&self.ids, Path::new(""))
    }

    fn id_to_fh(&self, id: fileid3) -> nfs_fh3 {
        match path_of(&self.ids, id) {
            Ok(rel) => nfs_fh3 {
                data: handles::encode(&rel),
            },
            // Unknown id: emit a handle that always fails rel_from_handle
            // (NUL is rejected) instead of aliasing the root.
            Err(_) => nfs_fh3 { data: vec![0] },
        }
    }

    fn fh_to_id(&self, fh: &nfs_fh3) -> Result<fileid3, nfsstat3> {
        let rel = handles::resolve(&self.ids, &fh.data)?;
        Ok(register(&self.ids, &rel))
    }

    async fn lookup(&self, dirid: fileid3, filename: &filename3) -> Result<fileid3, nfsstat3> {
        let dir = path_of(&self.ids, dirid)?;
        let component = lookup_component(filename)?;
        let root = self.root.clone();
        let ids = Arc::clone(&self.ids);
        run_blocking(move || fs_ops::lookup_sync(&root, &ids, &dir, &component)).await
    }

    async fn getattr(&self, id: fileid3) -> Result<fattr3, nfsstat3> {
        let rel = path_of(&self.ids, id)?;
        let root = self.root.clone();
        run_blocking(move || fs_ops::getattr_sync(&root, id, &rel)).await
    }

    async fn setattr(&self, _id: fileid3, _attr: sattr3) -> Result<fattr3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn read(
        &self,
        id: fileid3,
        offset: u64,
        count: u32,
    ) -> Result<(Vec<u8>, bool), nfsstat3> {
        let rel = path_of(&self.ids, id)?;
        let root = self.root.clone();
        run_blocking(move || fs_ops::read_sync(&root, &rel, offset, count)).await
    }

    async fn write(&self, _id: fileid3, _offset: u64, _data: &[u8]) -> Result<fattr3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn create(
        &self,
        _dirid: fileid3,
        _filename: &filename3,
        _attr: sattr3,
    ) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn create_exclusive(
        &self,
        _dirid: fileid3,
        _filename: &filename3,
    ) -> Result<fileid3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn mkdir(
        &self,
        _dirid: fileid3,
        _filename: &filename3,
    ) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn remove(&self, _dirid: fileid3, _filename: &filename3) -> Result<(), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn rename(
        &self,
        _from_dirid: fileid3,
        _from_filename: &filename3,
        _to_dirid: fileid3,
        _to_filename: &filename3,
    ) -> Result<(), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn symlink(
        &self,
        _dirid: fileid3,
        _linkname: &filename3,
        _symlink: &nfspath3,
        _attr: &sattr3,
    ) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn readlink(&self, id: fileid3) -> Result<nfspath3, nfsstat3> {
        let rel = path_of(&self.ids, id)?;
        let root = self.root.clone();
        run_blocking(move || fs_ops::readlink_sync(&root, &rel)).await
    }

    async fn readdir(
        &self,
        dirid: fileid3,
        start_after: fileid3,
        max_entries: usize,
    ) -> Result<ReadDirResult, nfsstat3> {
        let rel = path_of(&self.ids, dirid)?;
        let root = self.root.clone();
        let ids = Arc::clone(&self.ids);
        run_blocking(move || fs_ops::readdir_sync(&root, &ids, &rel, start_after, max_entries))
            .await
    }
}

#[cfg(test)]
use fs_ops::collect_names;
#[cfg(test)]
use nfsserve::nfs::nfsstring;
#[cfg(test)]
mod tests;

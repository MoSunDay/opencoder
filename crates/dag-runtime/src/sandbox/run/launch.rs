//! Launch namespace of `runc run`. runc refuses a mount whose destination is
//! the rootfs itself (runc 1.4+, opencontainers/runc#5070), so the tmpfs `/`
//! of the sandbox root is not an OCI entry for runc: the forked child
//! unshares a mount namespace, makes every mount private and mounts the tmpfs
//! on the run's anchor before exec'ing runc, which finds its rootfs there.
//! The namespace dies with `runc run`; the container keeps its own copy, the
//! anchor on the host stays empty and the node's mount table never shows it.
use crate::sandbox::host;
use std::{ffi::CString, io, os::unix::ffi::OsStrExt, path::Path};

/// The fork/exec setup of `runc run`, installed with `Command::pre_exec`.
pub(super) type Setup = Box<dyn FnMut() -> io::Result<()> + Send + Sync>;

/// Mount flags and filesystem data of `host::ROOT_TMPFS_OPTIONS` for mount(2).
fn tmpfs(options: &[&str]) -> (libc::c_ulong, String) {
    let mut flags = 0;
    let mut data = Vec::new();
    for option in options {
        match *option {
            "nosuid" => flags |= libc::MS_NOSUID,
            "nodev" => flags |= libc::MS_NODEV,
            "noexec" => flags |= libc::MS_NOEXEC,
            other => data.push(other),
        }
    }
    (flags, data.join(","))
}

/// The setup mounting the tmpfs `/` on `anchor`. Every argument is prepared
/// here, before the fork; the child only issues raw syscalls and a write to
/// stderr, which already points at the run's `private/start.log`.
pub(super) fn root_tmpfs(anchor: &Path) -> io::Result<Setup> {
    let anchor = CString::new(anchor.as_os_str().as_bytes())?;
    let (flags, data) = tmpfs(&host::ROOT_TMPFS_OPTIONS);
    let data = CString::new(data)?;
    Ok(Box::new(move || {
        // SAFETY: raw syscalls over prepared arguments; the namespace and the
        // mount exist in this child only and vanish with it.
        unsafe {
            step(
                b"DAG container launch: unshare mount namespace",
                libc::unshare(libc::CLONE_NEWNS),
            )?;
            // Without this, a shared `/` would propagate the tmpfs to the node.
            step(
                b"DAG container launch: make mounts private",
                libc::mount(
                    std::ptr::null(),
                    c"/".as_ptr(),
                    std::ptr::null(),
                    libc::MS_REC | libc::MS_PRIVATE,
                    std::ptr::null(),
                ),
            )?;
            step(
                b"DAG container launch: mount sandbox root tmpfs",
                libc::mount(
                    c"tmpfs".as_ptr(),
                    anchor.as_ptr(),
                    c"tmpfs".as_ptr(),
                    flags,
                    data.as_ptr().cast(),
                ),
            )
        }
    }))
}

/// Names a failed step on stderr before handing the raw error to the spawner,
/// which only receives the errno of a fork/exec callback.
fn step(what: &[u8], result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        return Ok(());
    }
    unsafe {
        libc::write(libc::STDERR_FILENO, what.as_ptr().cast(), what.len());
        libc::write(libc::STDERR_FILENO, c"\n".as_ptr().cast(), 1);
    }
    Err(io::Error::last_os_error())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmpfs_options_match_the_bundle_entry() {
        assert_eq!(
            tmpfs(&host::ROOT_TMPFS_OPTIONS),
            (
                libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                "mode=755,size=64m".to_owned()
            )
        );
        let entry = host::root_tmpfs();
        assert_eq!(entry["destination"], "/");
        assert_eq!(entry["type"], "tmpfs");
        assert_eq!(
            entry["options"],
            serde_json::json!(host::ROOT_TMPFS_OPTIONS)
        );
    }

    #[test]
    fn step_names_a_failed_step_on_stderr() {
        assert!(step(b"fine", 0).is_ok());
        let temp = tempfile::tempdir().unwrap();
        let log = temp.path().join("stderr.log");
        let file = std::fs::File::create(&log).unwrap();
        let saved = unsafe { libc::dup(libc::STDERR_FILENO) };
        unsafe {
            libc::dup2(
                std::os::unix::io::AsRawFd::as_raw_fd(&file),
                libc::STDERR_FILENO,
            );
        }
        let error = step(b"DAG container launch: probe", -1).unwrap_err();
        unsafe {
            libc::dup2(saved, libc::STDERR_FILENO);
            libc::close(saved);
        }
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "DAG container launch: probe\n"
        );
        assert!(error.raw_os_error().is_some());
    }
}

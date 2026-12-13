//! Per-thread Linux kernel DAC/ACL enforcement for in-process filesystem tools (03-2).
//!
//! When a session runs as a non-root `RunAsIdentity`, every filesystem tool (`read`,
//! `edit`, `ls`, `search`, `view_image`) executes its blocking VFS syscalls on a
//! single-use OS thread whose kernel credentials have been narrowed via:
//!   1. `unshare(CLONE_FS)` (private `umask` without mutating the worker process);
//!   2. `umask(0o077)`;
//!   3. `SYS_setgroups` + `SYS_setfsgid` + `SYS_setfsuid` (raw thread-local Linux
//!      syscalls — never broadcasting glibc NPTL `SIGSETXID` across sibling threads).
//!
//! The OS thread exits immediately after returning the result so dropped credentials
//! can never leak back into a Tokio worker or blocking pool thread.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{bail, Result};
use async_trait::async_trait;
use opencoder_core::platform::RunAsIdentity;
use opencoder_core::{Tool, ToolArc, ToolContext, ToolOutput};
use serde_json::Value;

/// Execute a blocking filesystem closure under `identity` when set.
/// When `identity` is `None`, runs on Tokio's regular blocking pool unchanged.
pub(crate) async fn run_as_fs<T, F>(identity: Option<RunAsIdentity>, f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let Some(identity) = identity else {
        return tokio::task::spawn_blocking(f)
            .await
            .map_err(|e| anyhow::anyhow!("fs tool task failed: {e}"));
    };
    run_on_dropped_thread(identity, f).await
}

#[cfg(target_os = "linux")]
async fn run_on_dropped_thread<T, F>(identity: RunAsIdentity, f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    if identity.uid == 0 || identity.gid == 0 {
        bail!(
            "refusing to run isolated fs tool with root credential (uid={}, gid={})",
            identity.uid,
            identity.gid
        );
    }
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<T>>();
    std::thread::Builder::new()
        .name("op-fs-drop".into())
        .spawn(move || {
            let outcome = (|| -> Result<T> {
                apply_thread_fs_identity(&identity)?;
                Ok(f())
            })();
            let _ = tx.send(outcome);
        })
        .map_err(|e| anyhow::anyhow!("spawn isolated fs thread: {e}"))?;
    rx.await
        .map_err(|_| anyhow::anyhow!("isolated fs thread exited without returning a result"))?
}

#[cfg(not(target_os = "linux"))]
async fn run_on_dropped_thread<T, F>(_identity: RunAsIdentity, _f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    bail!("RunAsIdentity filesystem isolation is only supported on Linux")
}

/// Drop ONLY the calling OS thread's filesystem credentials via raw Linux syscalls.
/// Automatically drops kernel `CAP_FS_MASK` (`CAP_DAC_OVERRIDE`, `CAP_DAC_READ_SEARCH`,
/// etc.) when transitioning `fsuid` from `0` to a non-zero UID.
#[cfg(target_os = "linux")]
fn apply_thread_fs_identity(identity: &RunAsIdentity) -> Result<()> {
    let groups: Vec<libc::gid_t> = if identity.groups.is_empty() {
        vec![identity.gid]
    } else {
        identity.groups.clone()
    };
    unsafe {
        if libc::unshare(libc::CLONE_FS) != 0 {
            let err = std::io::Error::last_os_error();
            bail!("unshare(CLONE_FS) failed: {err}");
        }
        libc::umask(0o077);
        if libc::syscall(libc::SYS_setgroups, groups.len(), groups.as_ptr()) != 0 {
            let err = std::io::Error::last_os_error();
            bail!("SYS_setgroups failed for uid {}: {err}", identity.uid);
        }
        let _ = libc::syscall(libc::SYS_setfsgid, identity.gid as libc::c_long);
        let actual_gid = libc::syscall(libc::SYS_setfsgid, !0u32 as libc::c_long);
        if actual_gid != identity.gid as libc::c_long {
            bail!(
                "SYS_setfsgid verification failed: expected {}, got {actual_gid}",
                identity.gid
            );
        }
        let _ = libc::syscall(libc::SYS_setfsuid, identity.uid as libc::c_long);
        let actual_uid = libc::syscall(libc::SYS_setfsuid, !0u32 as libc::c_long);
        if actual_uid != identity.uid as libc::c_long {
            bail!(
                "SYS_setfsuid verification failed: expected {}, got {actual_uid}",
                identity.uid
            );
        }
    }
    Ok(())
}

/// Rebind every filesystem/host tool in `registry` to enforce `run_as` when set.
pub(crate) fn bind_fs_tools(
    registry: &mut HashMap<String, ToolArc>,
    run_as: Option<&RunAsIdentity>,
) {
    let Some(id) = run_as.cloned() else {
        return;
    };
    let bound: Vec<ToolArc> = vec![
        Arc::new(BoundReadTool(id.clone())) as ToolArc,
        Arc::new(BoundEditTool(id.clone())) as ToolArc,
        Arc::new(BoundListTool(id.clone())) as ToolArc,
        Arc::new(BoundSearchTool(id.clone())) as ToolArc,
        Arc::new(BoundViewImageTool(id)) as ToolArc,
        Arc::new(BlockedSshPtyTool) as ToolArc,
    ];
    for tool in bound {
        if registry.contains_key(tool.name()) {
            registry.insert(tool.name().to_string(), tool);
        }
    }
}

struct BoundReadTool(RunAsIdentity);
#[async_trait]
impl Tool for BoundReadTool {
    fn name(&self) -> &str {
        super::read::ReadTool.name()
    }
    fn description(&self) -> &str {
        super::read::ReadTool.description()
    }
    fn parameters(&self) -> Value {
        super::read::ReadTool.parameters()
    }
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        super::read::execute_as(input, ctx, Some(&self.0)).await
    }
}

struct BoundEditTool(RunAsIdentity);
#[async_trait]
impl Tool for BoundEditTool {
    fn name(&self) -> &str {
        super::edit::EditTool.name()
    }
    fn description(&self) -> &str {
        super::edit::EditTool.description()
    }
    fn parameters(&self) -> Value {
        super::edit::EditTool.parameters()
    }
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        super::edit::execute_as(input, ctx, Some(&self.0)).await
    }
}

struct BoundListTool(RunAsIdentity);
#[async_trait]
impl Tool for BoundListTool {
    fn name(&self) -> &str {
        super::ls::ListTool.name()
    }
    fn description(&self) -> &str {
        super::ls::ListTool.description()
    }
    fn parameters(&self) -> Value {
        super::ls::ListTool.parameters()
    }
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        super::ls::execute_as(input, ctx, Some(&self.0)).await
    }
}

struct BoundSearchTool(RunAsIdentity);
#[async_trait]
impl Tool for BoundSearchTool {
    fn name(&self) -> &str {
        super::search::SearchTool.name()
    }
    fn description(&self) -> &str {
        super::search::SearchTool.description()
    }
    fn parameters(&self) -> Value {
        super::search::SearchTool.parameters()
    }
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        super::search::execute_as(input, ctx, Some(&self.0)).await
    }
}

struct BoundViewImageTool(RunAsIdentity);
#[async_trait]
impl Tool for BoundViewImageTool {
    fn name(&self) -> &str {
        super::view_image::ViewImageTool.name()
    }
    fn description(&self) -> &str {
        super::view_image::ViewImageTool.description()
    }
    fn parameters(&self) -> Value {
        super::view_image::ViewImageTool.parameters()
    }
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        super::view_image::execute_as(input, ctx, Some(&self.0)).await
    }
}

struct BlockedSshPtyTool;
#[async_trait]
impl Tool for BlockedSshPtyTool {
    fn name(&self) -> &str {
        super::ssh_pty::SshPtyTool.name()
    }
    fn description(&self) -> &str {
        super::ssh_pty::SshPtyTool.description()
    }
    fn parameters(&self) -> Value {
        super::ssh_pty::SshPtyTool.parameters()
    }
    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        Ok(ToolOutput::err(
            "ssh_pty is disabled for isolated non-root Operators; run ssh via bash under your Operator identity",
        ))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn run_as_fs_enforces_kernel_dac_without_mutating_caller_thread() {
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let secret = dir.path().join("root-only.txt");
        std::fs::write(&secret, "root-secret").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();

        let nobody = RunAsIdentity {
            uid: 65534,
            gid: 65534,
            groups: vec![65534],
            username: Some("nobody".into()),
        };
        let target = secret.clone();
        let err = run_as_fs(Some(nobody), move || std::fs::read_to_string(&target))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

        // Main thread credentials must remain root (fsuid == 0).
        let main_fsuid = unsafe { libc::syscall(libc::SYS_setfsuid, !0u32 as libc::c_long) };
        assert_eq!(main_fsuid, 0);
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "root-secret");
    }
}

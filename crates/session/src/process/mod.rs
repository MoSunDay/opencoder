//! Process ownership for node-launched tools.
//!
//! A configured node starts every external workload below the agent binary's
//! hidden supervisor. The supervisor is a child subreaper and holds a lease
//! pipe whose write end exists only in the node. Kernel-close on `SIGKILL`
//! therefore gives the supervisor a reliable crash notification.
//!
//! Linux uses pidfd, subreapers and a parent lease. Windows uses a parent-owned
//! Job Object and a start gate. Other platforms use direct child processes.

#[cfg(target_os = "linux")]
mod identity;
#[cfg(target_os = "linux")]
mod owned;
#[cfg(target_os = "linux")]
mod pidfd;
#[cfg(target_os = "linux")]
mod supervisor;
#[cfg(target_os = "linux")]
mod tracker;

#[cfg(all(not(target_os = "linux"), not(windows)))]
mod fallback;
#[cfg(windows)]
mod windows;

// Portability probe: compile the non-Linux fail-closed facade (and run its
// stub tests) on Linux hosts too, so its accept-and-ignore signatures cannot
// rot while native toolchains cannot reach them. The real module's consumers
// exist only off-Linux, so the probe silences dead-code noise.
#[cfg(all(test, target_os = "linux"))]
#[path = "fallback.rs"]
#[allow(dead_code)]
mod fallback_probe;

#[cfg(target_os = "linux")]
pub use owned::{command, configure_supervisor_binary, runc_command, OwnedSupervisor, SpawnLease};
#[cfg(target_os = "linux")]
pub use pidfd::SignalTarget;
#[cfg(target_os = "linux")]
pub use supervisor::{supervisor_main, RuncCleanup};
#[cfg(target_os = "linux")]
pub use tracker::{active_owned_processes, wait_for_owned_processes};

#[cfg(all(not(target_os = "linux"), not(windows)))]
pub use fallback::{
    active_owned_processes, command, configure_supervisor_binary, runc_command, supervisor_main,
    wait_for_owned_processes, OwnedSupervisor, RuncCleanup, SignalTarget, SpawnLease,
};
#[cfg(windows)]
pub use windows::*;

#[cfg(target_os = "linux")]
use anyhow::{Context, Result};
#[cfg(target_os = "linux")]
use std::ffi::{OsStr, OsString};
use tokio::process::Command;

pub(crate) mod env_sanitize;
mod runc_state;
pub use runc_state::remove_empty_runc_state;

/// Keep a hidden supervisor alive on outer future/handle drop so it can reap
/// descendants. Direct child fallbacks retain Tokio's kill-on-drop behavior.
pub fn configure_owned_command(command: &mut Command, supervised: bool) {
    command.kill_on_drop(!supervised);
}

/// Wait for a hidden supervisor to finish its cleanup. Only direct child
/// fallbacks may be force-killed by the outer runtime.
pub async fn wait_owned_child(
    child: &mut tokio::process::Child,
    supervised: bool,
) -> std::io::Result<std::process::ExitStatus> {
    if !supervised {
        child.start_kill()?;
    }
    child.wait().await
}

// Only the Linux supervisor consumes this split; keep it out of non-Linux
// builds so the fail-closed facade stays dead-code clean.
#[cfg(target_os = "linux")]
pub(crate) struct SupervisedWorkload<'a> {
    pub program: &'a OsStr,
    pub args: &'a [OsString],
    /// Privilege-drop identity parsed from `--uid/--gid/--groups` flags.
    pub identity: Option<opencoder_core::platform::RunAsIdentity>,
}

#[cfg(target_os = "linux")]
pub(crate) fn supervisor_args(command: &[OsString]) -> Result<SupervisedWorkload<'_>> {
    let (identity, rest) = identity::parse(command)?;
    let (program, args) = rest.split_first().context("supervised command missing")?;
    Ok(SupervisedWorkload {
        program: program.as_os_str(),
        args,
        identity,
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[tokio::test]
    async fn outer_timeout_never_force_kills_a_supervised_owner() {
        let mut command = Command::new("sh");
        command
            .args(["-c", "while :; do sleep 1; done"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_owned_command(&mut command, true);
        let mut child = command.spawn().unwrap();
        let pid = child.id().unwrap();
        let identity = pidfd::start_time(pid).unwrap();
        assert!(tokio::time::timeout(
            std::time::Duration::from_millis(25),
            wait_owned_child(&mut child, true)
        )
        .await
        .is_err());
        assert_eq!(pidfd::start_time(pid), Some(identity));
        child.start_kill().unwrap();
        child.wait().await.unwrap();
    }
}

/// Apply isolated session (`setsid`, giving `PGID == SID == child.pid`) and optional
/// `RunAsIdentity` privilege drop (`setgroups` -> `setgid` -> `setuid` -> `umask(0o077)`).
///
/// Must ONLY be called inside a `CommandExt::pre_exec` closure; uses strictly
/// async-signal-safe libc syscalls. Callers MUST NOT also call `process_group(0)`
/// on the same `Command` (a process group leader cannot call `setsid`).
#[cfg(unix)]
pub(crate) unsafe fn apply_setsid_and_drop_privileges(
    run_as: Option<(libc::uid_t, libc::gid_t, &[libc::gid_t])>,
) -> std::io::Result<()> {
    if libc::setsid() == -1 {
        return Err(std::io::Error::last_os_error());
    }
    if let Some((uid, gid, groups)) = run_as {
        #[cfg(target_os = "linux")]
        if libc::setgroups(groups.len(), groups.as_ptr()) == -1 {
            return Err(std::io::Error::last_os_error());
        }
        #[cfg(not(target_os = "linux"))]
        if libc::setgroups(groups.len() as libc::c_int, groups.as_ptr()) == -1 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::setgid(gid) == -1 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::setuid(uid) == -1 {
            return Err(std::io::Error::last_os_error());
        }
        libc::umask(0o077);
        #[cfg(target_os = "linux")]
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

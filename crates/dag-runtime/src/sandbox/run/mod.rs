mod config;
mod launch;
pub(crate) mod mounts;
mod output;
mod process;
mod recovery;

use super::{clone3::Backend, host};
use anyhow::{ensure, Context, Result};
use opencoder_dag::DagClaimedRun;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::process::Command;

pub(crate) use mounts::real_dir as validate_directory;
pub use output::ProcessFailure;
pub use process::{execute, StepProcess};
pub use recovery::cleanup as cleanup_run;

/// Per-run record under `container.json`; `execute` reads it to reach the
/// backend without the node configuration.
#[derive(Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub id: String,
    pub agent_uid: u32,
    /// Backend owning the run; records written before clone3 existed are runc.
    #[serde(default)]
    pub backend: Backend,
    /// Host path of the runners directory `dag-runner`, the clone3 launcher
    /// and relay; `None` for runc and for records written before clone3.
    #[serde(default)]
    pub runner: Option<PathBuf>,
}

pub struct RunContainer {
    root: PathBuf,
    id: String,
    cleaned: AtomicBool,
    /// Live clone3 sandbox; `None` for runc, whose state lives in `runc-state`.
    launcher: Option<super::clone3::launch::Launcher>,
}

impl RunContainer {
    pub async fn start(
        root: &Path,
        config: &opencoder_core::Config,
        run: &DagClaimedRun,
    ) -> Result<Self> {
        let backend = super::clone3::select(config)?;
        preflight(config)?;
        ensure!(
            opencoder_dag::artifacts::validate_run_id(&run.run_id),
            "invalid DAG run id"
        );
        std::fs::create_dir_all(root)?;
        mounts::real_dir(root)?;
        let id = format!("dag-run-{}", run.run_id);
        let mut owner = Self {
            root: root.to_path_buf(),
            id,
            cleaned: AtomicBool::new(false),
            launcher: None,
        };
        owner.cleanup().await?;
        owner.cleaned.store(false, Ordering::Release);
        if let Err(error) = owner.prepare(config, run, backend) {
            owner
                .cleanup()
                .await
                .context("cleanup failed DAG preparation")?;
            return Err(error);
        }
        let diagnostic = root.join("private/start.log");
        let stderr = std::fs::File::create(&diagnostic)?;
        let started = match backend {
            Backend::Runc => owner.start_runc(stderr).await.map(|_| None),
            Backend::Clone3 => owner.start_clone3(config, stderr).await.map(Some),
        };
        let launcher = match started {
            Ok(launcher) => launcher,
            Err(error) => {
                owner.cleanup().await?;
                return Err(error);
            }
        };
        owner.launcher = launcher;
        if let Err(error) = owner.startup_check(run).await {
            owner.cleanup().await?;
            return Err(error);
        }
        Ok(owner)
    }

    /// runc keeps the container's state under `runc-state`. Its rootfs is the
    /// anchor carrying the tmpfs `/` mounted by the child's launch namespace
    /// (`launch`), which disappears with `runc run`.
    async fn start_runc(&self, stderr: std::fs::File) -> Result<()> {
        let mut command = Command::new("runc");
        command
            .arg("--root")
            .arg(self.root.join("runc-state"))
            .args(["run", "--no-pivot", "--detach", "--bundle"])
            .arg(self.root.join("bundle"))
            .arg(&self.id)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr);
        let setup = launch::root_tmpfs(&host::root_dir(&self.root))
            .context("prepare DAG container launch")?;
        // SAFETY: the setup runs between fork and exec of `runc` with only
        // prepared arguments, raw syscalls and a write to stderr.
        unsafe { command.pre_exec(setup) };
        let failure = match command.status().await {
            Ok(status) if status.success() => return Ok(()),
            Ok(_) => None,
            // A fork/exec callback only forwards its errno; the setup names
            // the failed step in start.log before returning it.
            Err(error) => Some(error.to_string()),
        };
        let diagnostic = self.root.join("private/start.log");
        let bytes = super::output_limit::read_file_bounded(&diagnostic, "DAG startup", 64 * 1024)?;
        let mut details = String::from_utf8_lossy(&bytes).trim().to_owned();
        if let Some(error) = &failure {
            if !details.is_empty() {
                details.push(' ');
            }
            details.push_str(&format!("({error})"));
        }
        if details.is_empty() {
            details.push_str("without diagnostics");
        }
        anyhow::bail!("DAG container failed: {details}")
    }

    /// The clone3 sandbox is the runners directory's launcher process, whose
    /// stdin is this owner's lease over the sandbox's lifetime.
    async fn start_clone3(
        &self,
        config: &opencoder_core::Config,
        log: std::fs::File,
    ) -> Result<super::clone3::launch::Launcher> {
        let runner = host::runners_source(config)?.join(host::RUNNER);
        super::clone3::launch::spawn(&self.root, &runner, log).await
    }

    async fn startup_check(&self, run: &DagClaimedRun) -> Result<()> {
        let verified = execute(
            &self.root,
            StepProcess {
                key: "startup-check".into(),
                argv: vec![
                    format!("{}/{}", host::RUNNERS_MOUNT, host::RUNNER),
                    "check".into(),
                    run.run_id.clone(),
                ],
                env: vec![],
                cwd: "/workspace".into(),
                timeout_secs: Some(10),
            },
            tokio_util::sync::CancellationToken::new(),
            None,
        )
        .await;
        match verified {
            Ok((0, _)) => Ok(()),
            failure => Err(anyhow::anyhow!(
                "DAG container execution preflight failed: {failure:?}"
            )),
        }
    }

    fn prepare(
        &self,
        config: &opencoder_core::Config,
        run: &DagClaimedRun,
        backend: Backend,
    ) -> Result<()> {
        let source = config
            .dag
            .workspace_dir
            .as_deref()
            .context("DAG workspace_dir is required")?;
        let runners = host::runners_source(config)?;
        let uid = unsafe { libc::geteuid() };
        ensure!(
            uid != 65532,
            "node credential user cannot be the binary execution user"
        );
        // The root anchor stays empty on the host: the runtime mounts the
        // tmpfs `/` and every bind over it inside its own mount namespace.
        for directory in ["bundle/root", "private", "private/exec"] {
            std::fs::create_dir_all(self.root.join(directory))?;
        }
        // Only the OCI backend keeps container state under the run root.
        if backend == Backend::Runc {
            std::fs::create_dir_all(self.root.join("runc-state"))?;
        }
        mounts::permissions(&self.root.join("private"), uid, 0o700)?;
        opencoder_core::atomic_write(&self.root.join("private/identity"), run.run_id.as_bytes())?;
        mounts::overlay(
            source,
            &self.root.join("upper"),
            &self.root.join("work"),
            &self.root.join("workspace"),
        )?;
        mounts::permissions(&self.root.join("workspace"), uid, 0o2770)?;
        let value = config::render(&self.root, host::host_root(), config, run, uid, backend)?;
        opencoder_core::atomic_write(
            &self.root.join("bundle/config.json"),
            &serde_json::to_vec_pretty(&value)?,
        )?;
        opencoder_core::atomic_write(
            &self.root.join("container.json"),
            &serde_json::to_vec(&Receipt {
                id: self.id.clone(),
                agent_uid: uid,
                backend,
                runner: (backend == Backend::Clone3).then(|| runners.join(host::RUNNER)),
            })?,
        )?;
        Ok(())
    }

    pub async fn cleanup(&self) -> Result<()> {
        match &self.launcher {
            Some(launcher) => launcher.stop().await?,
            None => super::clone3::launch::stop_abandoned(&self.root).await?,
        }
        let state = self.root.join("runc-state");
        if state.join(&self.id).exists() {
            super::runc::delete_force(&state, &self.id).await?;
        }
        let root = self.root.clone();
        let unmount = tokio::task::spawn_blocking(move || {
            // The rootfs overlay only exists in run roots of pre-upgrade nodes.
            let result = mounts::unmount(&root.join("bundle/rootfs"))
                .and_then(|_| mounts::unmount(&root.join("workspace")));
            if let Err(error) = &result {
                tracing::error!(%error, path = %root.display(), "DAG mount cleanup failed");
            }
            result
        });
        finish_unmount(&self.cleaned, unmount).await
    }
}

async fn finish_unmount(
    cleaned: &AtomicBool,
    unmount: tokio::task::JoinHandle<Result<()>>,
) -> Result<()> {
    // A timeout cannot cancel the kernel's unmount. Keep ownership and wait
    // for the actual result, including slow NFS/OverlayFS writeback, before
    // reporting a terminal run or releasing its capacity.
    unmount.await.context("DAG cleanup task failed")??;
    cleaned.store(true, Ordering::Release);
    Ok(())
}

impl Drop for RunContainer {
    fn drop(&mut self) {
        if !self.cleaned.load(Ordering::Acquire) {
            let root = self.root.clone();
            let id = self.id.clone();
            let cleanup = move || {
                if let Err(error) = recovery::cleanup_abandoned(&root, &id) {
                    tracing::error!(%error, %id, "DAG container cleanup failed after owner dropped");
                }
            };
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn_blocking(cleanup);
            } else {
                std::thread::spawn(cleanup);
            }
        }
    }
}

pub fn preflight(config: &opencoder_core::Config) -> Result<()> {
    if super::clone3::select(config)? == Backend::Runc {
        ensure!(
            super::runc::runc_available(),
            "runc is required for every DAG run"
        );
    }
    let runners = host::runners_source(config)?;
    let source = config
        .dag
        .workspace_dir
        .as_deref()
        .context("DAG workspace_dir is required")?;
    mounts::real_dir(source)?;
    crate::nfs::read_only_mount(source)?;
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo")?;
    host::mounts(&mountinfo, host::host_root(), &runners)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Duration};

    #[tokio::test(start_paused = true)]
    async fn cleanup_keeps_ownership_until_slow_unmount_finishes() {
        let cleaned = Arc::new(AtomicBool::new(false));
        let (release, pending) = tokio::sync::oneshot::channel();
        let unmount = tokio::spawn(async move {
            pending.await?;
            Ok(())
        });
        let marker = cleaned.clone();
        let cleanup = tokio::spawn(async move { finish_unmount(&marker, unmount).await });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(21)).await;
        assert!(!cleanup.is_finished());
        assert!(!cleaned.load(Ordering::Acquire));
        release.send(()).unwrap();
        cleanup.await.unwrap().unwrap();
        assert!(cleaned.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn failed_unmount_preserves_ownership_for_cleanup_retry() {
        let cleaned = AtomicBool::new(false);
        let unmount = tokio::spawn(async { anyhow::bail!("fixture mount still busy") });
        let error = finish_unmount(&cleaned, unmount).await.unwrap_err();
        assert!(error.to_string().contains("fixture mount still busy"));
        assert!(!cleaned.load(Ordering::Acquire));
    }
}

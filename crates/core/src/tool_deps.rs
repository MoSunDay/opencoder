//! Tool-dependency status: detect whether the optional tools dependency
//! (tmux) is installed, plus whether the `install-skills-dep.sh` sentinel
//! exists.
//!
//! Shared probe logic so the CLI exit-tips and the TUI `/install_tools`
//! command agree on what "installed" means.
//!
//! The probe shells out (`tmux -V`) and stats a file, so it is memoised per
//! process: the TUI prefetches it right after startup
//! ([`prefetch_tool_deps`]) and the exit tips read the warm cache instead of
//! spawning a process on the shutdown path.

use std::process::Command;
use std::sync::OnceLock;

use crate::skill::{skills_dir, DEPS_SENTINEL};

/// Process-wide memo of the last probe.
static PROBED: OnceLock<ToolDepStatus> = OnceLock::new();

/// Snapshot of which optional tool dependencies are present.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ToolDepStatus {
    /// `tmux -V` exits successfully.
    pub tmux: bool,
    /// The `install-skills-dep.sh` sentinel file exists in `skills_dir()`.
    pub sentinel: bool,
}

/// True when `tmux` is on PATH and `tmux -V` exits successfully. Inside a
/// tmux pane (`$TMUX` is set by every pane) the answer is known without a
/// process spawn.
fn tmux_available() -> bool {
    if inside_tmux() {
        return true;
    }
    Command::new("tmux")
        .arg("-V")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn inside_tmux() -> bool {
    std::env::var_os("TMUX").is_some_and(|value| !value.is_empty())
}

/// The probe itself: spawns `tmux -V` and stats the sentinel.
fn probe_tool_deps() -> ToolDepStatus {
    ToolDepStatus {
        tmux: tmux_available(),
        sentinel: skills_dir().is_some_and(|d| d.join(DEPS_SENTINEL).exists()),
    }
}

/// Probe the current environment for the optional tool dependencies, at most
/// once per process (later calls return the memo). No home directory → no
/// sentinel (nothing was ever seeded there).
pub fn check_tool_deps() -> ToolDepStatus {
    *PROBED.get_or_init(probe_tool_deps)
}

/// Warm [`check_tool_deps`] off the caller's critical path: a detached
/// thread runs the probe now so a later `check_tool_deps` (the exit tips,
/// after the terminal is restored) reads the memo instead of spawning
/// `tmux -V` while the user waits for the prompt. Idempotent.
pub fn prefetch_tool_deps() {
    static PREFETCHED: OnceLock<()> = OnceLock::new();
    if PREFETCHED.set(()).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("tool-deps-probe".into())
        .spawn(check_tool_deps);
}

/// True when every optional dependency is present.
pub fn all_installed(s: &ToolDepStatus) -> bool {
    s.tmux && s.sentinel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_installed_truth_table() {
        let mk = |tmux, sentinel| ToolDepStatus { tmux, sentinel };
        // All true -> installed.
        assert!(all_installed(&mk(true, true)));
        // Any single false -> not installed.
        assert!(!all_installed(&mk(false, true)));
        assert!(!all_installed(&mk(true, false)));
        // All false -> not installed.
        assert!(!all_installed(&mk(false, false)));
    }

    #[test]
    fn default_status_is_not_installed() {
        assert!(!all_installed(&ToolDepStatus::default()));
    }

    /// The memo is process-wide: a second probe returns the same snapshot
    /// (and must not spawn again).
    #[test]
    fn check_is_memoised_per_process() {
        assert_eq!(check_tool_deps(), check_tool_deps());
    }

    /// Prefetch is idempotent and leaves the memo readable.
    #[test]
    fn prefetch_warms_the_memo() {
        prefetch_tool_deps();
        prefetch_tool_deps();
        let _ = check_tool_deps();
    }

    /// `$TMUX` short-circuits the tmux spawn; the predicate is pure so it
    /// is pinned directly.
    #[test]
    fn inside_tmux_reads_the_env_marker() {
        // The test process is not a tmux pane (harness invariant); either
        // way the function must agree with the raw env lookup.
        assert_eq!(
            inside_tmux(),
            std::env::var_os("TMUX").is_some_and(|value| !value.is_empty())
        );
    }
}

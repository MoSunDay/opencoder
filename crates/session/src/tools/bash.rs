//! Host command tool; Bash-specific timeout inference stays in bash/timeout.rs.
pub mod bg_launch;
#[cfg(all(test, unix))]
use super::bg::{kill_all, list, test_registry_mutex};
#[cfg(all(test, unix))]
use super::command::BASH_TIMEOUT_DISPLAY_SECS;
pub(crate) use super::command::{process_group, BASH_TIMEOUT_MARKER, BASH_TIMEOUT_SECS};
pub use super::command::{resolve_foreground_timeout_secs, ShellTool as BashTool};
#[cfg(all(test, unix))]
use opencoder_core::Tool;
#[cfg(all(test, unix))]
mod tests;

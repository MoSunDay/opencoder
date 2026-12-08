//! TUI bootstrap: config load, session resume/create, terminal setup.
//! Extracted from `app.rs` to keep that file under the 800-line iteration cap.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use opencoder_core::{resolve_agent, Config};
use opencoder_llm::ChatStream;
use opencoder_session::{ResumeRepairs, SessionState};
use opencoder_store::Store;
use ratatui::backend::CrosstermBackend;

use crate::app_helpers::{
    open_store, preferred_explicit_model, reapply_session_model_deferred, resume_hint,
    spawn_model_persist,
};
use crate::copy_wrap::{WrapAwareBackend, WrapPlan};
use crate::render::Term;
use crate::terminal::TerminalGuard;
use crate::TuiOpts;

/// Apply the process-level model before constructing either the client or a
/// resumed session. Keeping this as a small seam lets bootstrap tests exercise
/// the same precedence rule without entering a terminal.
fn apply_cli_model(config: &mut Config, model: Option<&str>) -> bool {
    model.is_some_and(|model| config.apply_explicit_model(model))
}

/// Entry point: load config, resume or create a session, enter the terminal,
/// then drive the event loop via `super::run_app`.
pub async fn run(opts: &TuiOpts) -> Result<()> {
    crate::boot_clock::mark();
    let t_total = Instant::now();
    let t_config_client = Instant::now();
    let workdir = opts
        .workdir
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    Config::ensure_global_config().context("create ~/.opencoder/config.json")?;
    let env_model = std::env::var("OPENCODER_MODEL").ok();
    let explicit_model = preferred_explicit_model(opts.model.as_deref(), env_model.as_deref());
    let mut config = Config::load(&workdir)?;
    apply_cli_model(&mut config, opts.model.as_deref());
    let t_store = Instant::now();
    let store: Arc<dyn Store> = open_store(&workdir).await?;
    let store_ms = t_store.elapsed().as_millis() as u64;
    let stored = if let Some(id) = &opts.session {
        let effective_id = match store.get_subagent_task(id).await? {
            Some(task) if store.get_session(id).await?.is_none() => task.parent_session_id,
            _ => id.clone(),
        };
        let runtime = store.harness_runtime(&effective_id).await?;
        if runtime.is_none() && store.last_message_seq(&effective_id).await? > 0 {
            Some(opencoder_core::harness::HarnessRuntime::default())
        } else {
            runtime
        }
    } else {
        None
    };
    if stored
        .as_ref()
        .is_some_and(|runtime| runtime.remote.is_some())
    {
        anyhow::ensure!(
            config.opencoder_server.enabled,
            "This is a remote task; enable opencoder_server.enabled to resume it"
        );
    }
    let harness = if let Some(runtime) = &stored {
        anyhow::ensure!(
            runtime.remote.is_some() || opts.harness.is_none_or(|h| h == runtime.harness),
            "harness is fixed when the session starts"
        );
        runtime.harness
    } else {
        opts.harness.unwrap_or_else(|| {
            opencoder_core::harness::agent_harness(&crate::fresh_agent_name(opts, &config))
        })
    };
    let (config, client, active_terminal): (Config, Arc<dyn ChatStream>, Option<ActiveTerminal>) =
        if harness == opencoder_core::harness::Harness::Codex || config.opencoder_server.enabled {
            let client = opencoder_session::harness::configured_client(config.clone());
            (config, client, None)
        } else {
            match crate::onboarding::build_ready_client(&config) {
                Ok(concrete_client) => (config, Arc::new(concrete_client), None),
                // The wizard can fix endpoint/credential problems: run it as before.
                Err(crate::onboarding::StartupFailure::Credentials(startup_error)) => {
                    let mut terminal = ActiveTerminal::enter()?;
                    match crate::onboarding::run(
                        &mut terminal.terminal,
                        &workdir,
                        opts.model.as_deref(),
                        config,
                        startup_error,
                    )
                    .await?
                    {
                        crate::onboarding::OnboardingOutcome::Ready { config, client } => {
                            (*config, Arc::new(client), Some(terminal))
                        }
                        crate::onboarding::OnboardingOutcome::Exit => return Ok(()),
                    }
                }
                // Unbuildable (invalid proxy env/header/base_url scheme) cannot be
                // fixed from the wizard — entering it would loop Save-fail forever.
                // Enter the app instead with a stub client that fails every turn
                // with this reason, so the user sees the root cause per turn.
                Err(crate::onboarding::StartupFailure::Unbuildable(error)) => {
                    let reason = format!("{error:#}");
                    tracing::warn!(
                        reason = %reason,
                        "model client unbuildable; entering the UI with turn-level errors"
                    );
                    (
                        config,
                        Arc::new(crate::onboarding::UnbuildableClient { reason }),
                        None,
                    )
                }
            }
        };
    let config_client_ms = t_config_client.elapsed().as_millis() as u64;

    // Mirror ts-owned sessions into the central ts registry (`<data_root>/ts.db`)
    // when one exists; a pure tui/run with no ts usage is unaffected.
    let t_mirror = Instant::now();
    let store: Arc<dyn Store> = crate::ts_mirror::maybe_wrap(store, &workdir).await;
    let mirror_ms = t_mirror.elapsed().as_millis() as u64;

    // Resume an existing session if --session was given, otherwise start fresh.
    let t_session = Instant::now();
    let remote_session = if let Some(id) = &opts.session {
        crate::remote::load(id, config.clone(), client.clone(), store.clone(), &workdir).await?
    } else {
        None
    };
    let mut session = if let Some(remote) = remote_session {
        remote
    } else if let Some(id) = &opts.session {
        let existing = store.get_session(id).await?;
        // If not found as a session, try as a subagent task_id to resolve
        // the parent session.
        let task = if existing.is_none() {
            store.get_subagent_task(id).await?
        } else {
            None
        };
        if existing.is_none() && task.is_none() {
            // Unknown id — this is the tmux launch path where `ts_start`
            // allocated an id but deliberately did NOT seed a session row.
            // Create a fresh session that persists lazily on first record.
            // Fresh-session agent choice: --agent > active file-agent marker
            // > config default (headless run-path parity).
            let agent_name = crate::fresh_agent_name(opts, &config);
            let agent = resolve_agent(&agent_name)
                .or_else(|| resolve_agent("act"))
                .context("agent")?;
            SessionState::new(
                id.clone(),
                agent,
                config.clone(),
                client.clone(),
                workdir.clone(),
            )
            .with_store(store.clone())
            .ts_origin()
        } else {
            let effective_id = task
                .map(|t| t.parent_session_id)
                .unwrap_or_else(|| id.clone());
            // Pure data load — startup must not block re-running pending
            // subagents (minutes-scale). `replay_cancelled_tasks` on the
            // next user turn owns the replay, mirroring `/task` switches. The
            // durable repairs (stuck-child cancel marks, synthesized dangling
            // tool results) are idempotent, so they run detached rather than
            // putting two write transactions before the first frame.
            let (session, repairs) = opencoder_session::resume::resume_deferred(
                store.clone(),
                &effective_id,
                config.clone(),
                client.clone(),
                workdir.clone(),
            )
            .await?;
            spawn_repairs(store.clone(), &effective_id, repairs);
            session
        }
    } else {
        // Plain fresh startup. Fresh-session agent choice: --agent >
        // active file-agent marker > config default (headless run-path
        // parity).
        let agent_name = crate::fresh_agent_name(opts, &config);
        let agent = resolve_agent(&agent_name)
            .or_else(|| resolve_agent("act"))
            .context("agent")?;
        // Lazy row: the first persisted record materializes the row (see
        // `SessionState::persist`). An eager insert here put a write
        // transaction on the first-frame path, where a concurrent writer on
        // the same workdir's store delayed startup by the busy-timeout.
        // Nothing on the startup path needs the row: the id is already
        // known in memory, and an empty row would be hidden from `/task`
        // and `/fork` anyway (`has_user_message` gates both pickers).
        SessionState::new(
            opencoder_session::runner::new_id(),
            agent,
            config.clone(),
            client.clone(),
            workdir.clone(),
        )
        .with_store(store.clone())
    };
    session.harness.literal_mentions = true;
    if stored.is_some() && session.harness.remote.is_none() {
        anyhow::ensure!(
            opencoder_core::harness::matches_requested_env(&session.harness, &opts.envs),
            "environment is fixed when the session starts"
        );
        anyhow::ensure!(
            opts.model.is_none()
                || harness != opencoder_core::harness::Harness::Codex
                || opts.model == session.harness.model,
            "Codex model is fixed when the session starts"
        );
    } else if stored.is_none() && session.messages.is_empty() {
        session.harness = opencoder_core::harness::fresh_runtime(
            harness,
            Some(harness),
            opts.envs.clone(),
            opts.model.clone(),
        );
    }
    let session_ms = t_session.elapsed().as_millis() as u64;

    // Re-apply the same environment/CLI winner after resume restored the stored
    // model. Memory is updated synchronously; the two durable writes (model,
    // then metadata) run detached so a contended store cannot hold the first
    // frame. Fresh rows stay lazy and produce no write at all.
    let local = session.harness.remote.is_none();
    let pending_model = reapply_session_model_deferred(
        &mut session,
        &explicit_model
            .clone()
            .filter(|_| harness == opencoder_core::harness::Harness::Opencoder && local),
    );
    spawn_model_persist(pending_model);

    let session_id = session.id.clone();
    // The resumed SessionState is authoritative: its durable Shared model and
    // post-startup override config may differ from the pre-resume snapshot.
    let config = session.config.clone();
    let client = session.client.clone();
    let compaction_threshold = session.config.compaction.context_threshold;
    let context_limit = session.effective_context_limit();

    // Terminal enter/restore is RAII: `TerminalGuard`'s Drop — and the panic
    // hook it installs — restore raw/alt-screen/mouse/kitty state on ANY exit
    // path (normal return, `?` error, or a panic that unwinds). This removes
    // the old "cleanup only ran on the happy path" trap that bricked the
    // terminal on any panic, leaving the user with a frozen last frame, no
    // echo, and ineffective Ctrl+C/D.
    let t_terminal = Instant::now();
    let mut active_terminal = match active_terminal {
        Some(terminal) => terminal,
        None => ActiveTerminal::enter()?,
    };
    let terminal_ms = t_terminal.elapsed().as_millis() as u64;

    let stages = [
        ("config_client", config_client_ms),
        ("store", store_ms),
        ("mirror", mirror_ms),
        ("session", session_ms),
        ("terminal", terminal_ms),
    ];
    tracing::info!(
        config_client_ms,
        store_ms,
        mirror_ms,
        session_ms,
        terminal_ms,
        total_ms = t_total.elapsed().as_millis() as u64,
        "tui bootstrap stages"
    );
    if let Some((stage, ms)) = stages
        .iter()
        .copied()
        .max_by_key(|s| s.1)
        .filter(|s| s.1 > 1000)
    {
        tracing::warn!(
            slowest_stage = stage,
            slowest_ms = ms,
            "slow tui bootstrap stage"
        );
    }

    let result = super::run_app(
        opts,
        &explicit_model,
        &mut active_terminal.terminal,
        session,
        store,
        session_id,
        compaction_threshold,
        context_limit,
        workdir,
        config,
        client,
    )
    .await;

    // Restore the tmux status bar and terminal before printing the hint.
    drop(active_terminal);
    let final_id = result?;
    eprintln!("\n\x1b[2m{}\x1b[0m", resume_hint(&final_id));
    Ok(())
}

/// A fully-entered terminal whose Drop restores both terminal state and the
/// tmux status bar. Keeping it as one value lets onboarding hand the same live
/// screen to the normal chat loop without a leave/re-enter flicker.
struct ActiveTerminal {
    terminal: Term,
    guard: Option<TerminalGuard>,
    tmux_bar_prev: Option<bool>,
}

impl ActiveTerminal {
    fn enter() -> Result<Self> {
        let tmux_bar_prev = crate::tmux_bar::hide();
        let guard = match TerminalGuard::enter() {
            Ok(guard) => guard,
            Err(error) => {
                crate::tmux_bar::restore(tmux_bar_prev);
                return Err(error);
            }
        };
        // The wrap-aware backend shares its per-frame WrapPlan with the
        // renderer, so copy mode can mark display-only wrap boundaries and
        // let terminal-native copy join them without newlines.
        let backend = WrapAwareBackend::new(
            CrosstermBackend::new(std::io::stdout()),
            Rc::new(RefCell::new(WrapPlan::default())),
        );
        let mut terminal = match Term::new(backend) {
            Ok(terminal) => terminal,
            Err(error) => {
                drop(guard);
                crate::tmux_bar::restore(tmux_bar_prev);
                return Err(error.into());
            }
        };
        // tmux retains its alternate-screen grid; force a clean first frame.
        if let Err(error) = terminal.clear() {
            drop(guard);
            crate::tmux_bar::restore(tmux_bar_prev);
            return Err(error.into());
        }
        Ok(Self {
            terminal,
            guard: Some(guard),
            tmux_bar_prev,
        })
    }
}

impl Drop for ActiveTerminal {
    fn drop(&mut self) {
        drop(self.guard.take());
        crate::tmux_bar::restore(self.tmux_bar_prev);
    }
}

/// Durable resume repairs run detached: every failure is logged inside
/// `ResumeRepairs::apply` and both repairs are re-derived by the next resume
/// when missed, so a slow or contended store never delays the first frame.
fn spawn_repairs(store: Arc<dyn Store>, session_id: &str, repairs: ResumeRepairs) {
    if repairs.is_empty() {
        return;
    }
    let session_id = session_id.to_string();
    tokio::spawn(async move {
        repairs.apply(store, &session_id).await;
    });
}

/// Upper bound on the cooperative worker shutdown wait. A quitting turn
/// normally finishes cancelling well inside this; a tool or subagent that
/// ignores cancellation is aborted instead of holding the terminal hostage.
/// Together with the input drain this keeps every exit under the 3 s budget.
pub(super) const SHUTDOWN_WORKER_TIMEOUT: std::time::Duration =
    std::time::Duration::from_millis(1500);

/// Disarm the liveness supervisor and bound the worker shutdown wait.
///
/// Called after the main event loop exits. The `cmd_tx` drop signals the
/// worker to stop; a worker still running after [`SHUTDOWN_WORKER_TIMEOUT`]
/// is aborted. Aborting is safe: the event flusher's store writes are
/// transactional (a cancelled write rolls back, never half-lands), and the
/// worst case loses the final events of a turn the user already abandoned.
pub(super) async fn finish(
    supervisor_active: &std::sync::atomic::AtomicBool,
    cmd_tx: tokio::sync::mpsc::Sender<crate::worker::UiCmd>,
    worker: tokio::task::JoinHandle<()>,
) {
    use std::sync::atomic::Ordering;
    supervisor_active.store(false, Ordering::Relaxed);
    drop(cmd_tx);
    let mut worker = worker;
    if tokio::time::timeout(SHUTDOWN_WORKER_TIMEOUT, &mut worker)
        .await
        .is_err()
    {
        tracing::warn!(
            timeout_ms = SHUTDOWN_WORKER_TIMEOUT.as_millis() as u64,
            "worker ignored shutdown; aborting it"
        );
        worker.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_cli_model, finish, SHUTDOWN_WORKER_TIMEOUT};

    #[test]
    fn cli_model_precedes_every_configured_mode() {
        use opencoder_core::{Config, ConfigMode, ModeConfig, ModesConfig};

        let mut config = Config {
            model: "cli/override".into(),
            modes: ModesConfig {
                shared: ModeConfig {
                    model: Some("shared/model".into()),
                    max_tokens: Some(200),
                    ..Default::default()
                },
                act: Some(ModeConfig {
                    model: Some("act/model".into()),
                    ..Default::default()
                }),
                plan: Some(ModeConfig {
                    model: Some("plan/model".into()),
                    ..Default::default()
                }),
            },
            ..Default::default()
        };

        assert!(apply_cli_model(&mut config, Some("cli/override")));
        for mode in [ConfigMode::Shared, ConfigMode::Act, ConfigMode::Plan] {
            assert_eq!(config.effective_for_mode(mode).model, "cli/override");
        }
        assert_eq!(config.modes.shared.max_tokens, Some(200));
        assert!(!apply_cli_model(&mut config, Some("cli/override")));
        assert!(!apply_cli_model(&mut config, None));
    }

    /// Normal exit path: `finish` disarms the supervisor flag and drops the
    /// command sender so the cooperative worker drains its channel and exits.
    #[tokio::test]
    async fn finish_disarms_supervisor_and_closes_channel_on_prompt_exit() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::mpsc;

        let supervisor_active = AtomicBool::new(true);
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<crate::worker::UiCmd>(4);
        // Cooperative worker: loops until the sender half is dropped.
        let worker = tokio::spawn(async move { while cmd_rx.recv().await.is_some() {} });

        finish(&supervisor_active, cmd_tx, worker).await;

        assert!(!supervisor_active.load(Ordering::Relaxed));
    }

    /// Stalled exit path: if the worker ignores cancellation, `finish` aborts
    /// it within `SHUTDOWN_WORKER_TIMEOUT` instead of hanging forever.
    #[tokio::test]
    async fn finish_aborts_stalled_worker_within_bound() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        use tokio::sync::mpsc;

        let supervisor_active = AtomicBool::new(true);
        let (cmd_tx, _cmd_rx) = mpsc::channel::<crate::worker::UiCmd>(4);
        // A worker that never completes on its own.
        let worker = tokio::spawn(async {
            std::future::pending::<()>().await;
        });

        let start = Instant::now();
        finish(&supervisor_active, cmd_tx, worker).await;
        let elapsed = start.elapsed();

        assert!(
            elapsed >= SHUTDOWN_WORKER_TIMEOUT,
            "the cooperative grace window must actually elapse: {elapsed:?}"
        );
        assert!(
            elapsed < SHUTDOWN_WORKER_TIMEOUT + Duration::from_millis(500),
            "finish should abort a stalled worker right after the bound, took {elapsed:?}"
        );
        assert!(!supervisor_active.load(Ordering::Relaxed));
    }

    /// The exit budget is a hard product requirement: input drain
    /// (`input::DRAIN_CAP`) plus the worker grace window must leave room for
    /// terminal restore inside 3 s.
    #[test]
    fn shutdown_grace_window_fits_the_three_second_exit_budget() {
        assert!(SHUTDOWN_WORKER_TIMEOUT <= std::time::Duration::from_secs(2));
        assert_eq!(
            SHUTDOWN_WORKER_TIMEOUT,
            std::time::Duration::from_millis(1500)
        );
    }

    /// Startup path contract: the synchronous session-row insert, the inline
    /// model persist and the inline resume repairs were each a write
    /// transaction on the first-frame path. None may return to the
    /// production half of this file (the test half is excluded so its own
    /// literals cannot satisfy the check).
    #[test]
    fn startup_path_performs_no_synchronous_session_writes() {
        let source = include_str!("app_bootstrap.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        assert!(
            !production.contains("ensure_session_row("),
            "startup must not insert the session row eagerly; `persist` creates it lazily"
        );
        assert!(
            !production.contains("reapply_session_model("),
            "startup must use `reapply_session_model_deferred` + `spawn_model_persist`"
        );
        assert!(
            !production.contains("resume::resume("),
            "startup must use `resume_deferred` and hand repairs to `spawn_repairs`"
        );
        assert!(production.contains("spawn_repairs("));
        assert!(production.contains("spawn_model_persist("));
    }
}

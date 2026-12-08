mod agent_override;
pub mod config_cmd;
pub mod daemon;
pub mod display;
pub mod exit_tips;
pub mod install_tools;
pub mod model_override;
pub mod run;
mod run_image;
pub mod session_cmd;
pub mod todos_cmd;
mod todos_interrupt;
pub mod ts;
pub mod update;

use std::path::{Path, PathBuf};

use clap::{ArgGroup, Args, Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "opencoder",
    version,
    long_version = opencoder_core::version::VERSION_LONG,
    about = "High-performance minimal coding agent (Rust)"
)]
pub struct Cli {
    /// Select an execution harness for a new session.
    #[arg(long, global = true, value_name = "HARNESS")]
    pub wrap: Option<opencoder_core::harness::Harness>,
    /// Submit this requirement and exit after streaming the response.
    #[arg(long, global = true)]
    pub cmd: Option<String>,
    /// Environment passed to the harness process. Repeat for multiple variables.
    #[arg(long, global = true, value_name = "KEY=VALUE", value_parser = opencoder_core::harness::parse_env)]
    pub envs: Vec<(String, String)>,
    #[command(subcommand)]
    pub command: Option<Command>,
    /// Compat alias selecting this local CLI front-end (the former
    /// `opencoder-cli` crate, now `opencoder-local` behind the `opencoder`
    /// binary). No behavioral effect; `opencoder --cli run ...` parses the
    /// same as `opencode run ...`.
    #[arg(long, global = true)]
    pub cli: bool,
    /// Print machine-readable version, commit and fleet protocol metadata.
    #[arg(long, global = true)]
    pub build_info: bool,
    #[arg(long, global = true)]
    pub workdir: Option<PathBuf>,
    /// Override the agent system prompt with the contents of this file.
    /// A standard bash/subagent usage preamble is appended automatically.
    #[arg(long, global = true)]
    pub prompt_file: Option<PathBuf>,
    /// Resume a specific session by id.
    #[arg(short, long, global = true, conflicts_with = "continue_")]
    pub session: Option<String>,
    /// Override the model for this run, as "{provider}/{model_id}"
    /// (e.g. "anthropic/claude-3"). Bound to the session: new sessions
    /// persist it; resuming with --model re-applies it (explicit choice
    /// wins over the stored model) and re-persists so later resumes honor it.
    #[arg(long, global = true, value_name = "MODEL")]
    pub model: Option<String>,
    /// Override the agent for this run, as a builtin name (act/plan/explore/build).
    /// New sessions use it as the primary agent and persist the choice; resuming
    /// with --agent re-applies it (explicit choice wins over the stored agent)
    /// and re-persists so later resumes honor it.
    #[arg(long, global = true, value_name = "AGENT", value_parser = parse_agent_name)]
    pub agent: Option<String>,
    /// Resume the most recent session for this workdir.
    #[arg(
        long,
        global = true,
        default_value_t = false,
        conflicts_with = "session"
    )]
    pub continue_: bool,
    /// Fork (copy) the resumed session before continuing, leaving the original untouched.
    #[arg(long, global = true, default_value_t = false)]
    pub fork: bool,
    #[arg(long, global = true, default_value_t = false)]
    pub verbose: bool,
    /// Attach an image (local file path) to the prompt. May be repeated.
    /// The file is read and embedded as a base64 data URI and sent to a
    /// vision-capable model. Put `--image` before the prompt text so the
    /// trailing prompt arg does not swallow it.
    #[arg(long = "image", global = true, value_name = "PATH")]
    pub image: Vec<String>,
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        conflicts_with = "cmd"
    )]
    pub prompt: Vec<String>,
}

/// Clap value parser for `--agent`: the value must resolve to a builtin
/// agent, so an unknown or removed name fails at parse time with a clear
/// message instead of a late runtime error after resume bookkeeping ran.
/// Validates against [`opencoder_core::resolve_agent`] (the same resolver the
/// fresh-session and resume paths use) so no previously-accepted builtin is
/// newly rejected. The reverted sandbox-mode interlude spelled the read-only
/// primary `sandbox`; that name now gets an explicit pointer to its `plan`
/// restoration.
pub fn parse_agent_name(s: &str) -> Result<String, String> {
    if opencoder_core::resolve_agent(s).is_some() {
        return Ok(s.to_string());
    }
    let agents = opencoder_core::builtin_agents();
    let mut known: Vec<&str> = agents.iter().map(|a| a.name.as_str()).collect();
    known.sort_unstable();
    let hint = if s == "sandbox" {
        " (the 'sandbox' agent was renamed back to 'plan')"
    } else {
        ""
    };
    Err(format!(
        "unknown agent '{s}'{hint}; expected one of: {}",
        known.join(", ")
    ))
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Headless one-shot: run a prompt and stream output to stdout.
    Run {
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            conflicts_with = "cmd"
        )]
        prompt: Vec<String>,
    },
    /// Start the interactive TUI.
    Tui,
    /// Run the TUI inside a tmux session that survives SSH disconnect.
    /// `ts` has the short alias `rs`: `rs -l`/`rs --list` lists managed tmux
    /// sessions **globally** (every workdir, each with its live workdir path)
    /// plus stopped sessions registered in the central ts registry (`ts.db`),
    /// `rs -r <id>` globally reattaches or cold-starts a stopped one in its
    /// recorded workdir, `rs -c` globally
    /// cleans stopped ts-owned sessions across all workdirs, and `rs -d <id>`
    /// removes one exact global session. A bare `ts`/`rs` **always
    /// creates a fresh session**; resume an existing one with `ts -r <id>`.
    #[command(alias = "rs")]
    Ts {
        /// List all sessions: live managed tmux sessions from every workdir
        /// (path from tmux) plus ts-registered stopped sessions from the registry.
        #[arg(short, long, conflicts_with_all = ["resume", "clean", "delete"])]
        list: bool,
        /// Globally resume/attach by id (live: attach; stopped: cold-start in
        /// its recorded workdir). Accepts a unique displayed id prefix, a full
        /// `opencoder-<id>`/bare id, or `$index`.
        #[arg(short, long, conflicts_with_all = ["list", "clean", "delete"])]
        resume: Option<String>,
        /// Globally delete stopped ts-owned sessions no longer running in tmux.
        #[arg(short, long, default_value_t = false, conflicts_with_all = ["list", "resume", "delete"])]
        clean: bool,
        /// Remove one global tmux session and its ts-owned Store record. Accepts
        /// the unique id prefix shown by `ts -l`, a full id, or live `$index`.
        #[arg(short = 'd', long = "delete", value_name = "ID", conflicts_with_all = ["list", "resume", "clean"])]
        delete: Option<String>,
    },
    /// Unified fleet entry point: run the web server or register as an
    /// execution node. Exactly one of --server / --client is required.
    #[command(group(
        ArgGroup::new("daemon_mode")
            .args(["server", "client"])
            .required(true)
            .multiple(false)
    ))]
    Daemon {
        /// Run the web server: registry + fleet dispatch + local engine.
        #[arg(long, default_value_t = false, conflicts_with = "client")]
        server: bool,
        /// Register to a server as an execution node (requires --remote).
        #[arg(long, default_value_t = false)]
        client: bool,
        #[command(flatten)]
        opts: DaemonOpts,
    },
    /// Print the resolved configuration (defaults < config files < env vars < --model).
    Config {
        #[command(subcommand)]
        sub: Option<ConfigSub>,
    },
    /// List known models from the resolved config.
    Models,
    /// Session management (list / show / delete). Uses the local store.
    Session {
        #[command(subcommand)]
        sub: SessionSub,
    },
    /// Durable parent-workflow orchestration over focused TODO sessions.
    Todos {
        #[command(subcommand)]
        sub: TodosSub,
    },
    /// Detect and install the optional tools dependencies (tmux). Runs the
    /// embedded `install-skills-dep.sh` with inherited stdio (a sudo password
    /// may be required), then re-seeds the dep-gated skills. Ported from the
    /// former TUI `/install_tools` slash command.
    InstallTools,
    /// Self-update: clone latest main, rebuild, and swap the PATH binary.
    /// Runs a built-in prompt through the headless agent so the agent itself
    /// performs the clone/build/replace steps (handling the busy case).
    Update,
}

/// Shared flag bundle for `opencoder daemon`, flattened into the [`Command::Daemon`]
/// subcommand. Server-only flags (`--host`/`--port`/`--web`) are ignored in
/// client mode and vice versa (`--remote`/`--name`); every field is plain
/// data so the dispatch arm stays a pure match on [`daemon::DaemonAction`].
#[derive(Args, Debug)]
pub struct DaemonOpts {
    /// Server bind host (server mode only).
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    /// Server bind port, 0 lets the OS pick a free one (server mode only).
    #[arg(long, default_value_t = 0)]
    pub port: u16,
    /// Serve the bundled web frontend (server mode only).
    #[arg(long, default_value_t = true)]
    pub web: bool,
    /// Bearer token. Server mode: --token, then OPENCODER_SERVER_TOKEN, then
    /// an auto-generated token printed to stderr. Client mode: --token, then
    /// OPENCODER_SERVER_TOKEN only -- a node never auto-generates a token.
    #[arg(long)]
    pub token: Option<String>,
    /// Server base URL (e.g. http://127.0.0.1:8080). Required with --client.
    #[arg(long)]
    pub remote: Option<String>,
    /// Friendly unique node name override (client mode only). Defaults to a
    /// hostname-derived label with a short process-local suffix.
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum ConfigSub {
    /// Show the merged config as JSON.
    Show,
    /// Set the default model and persist it to the repo config (use --global for the global config).
    Set {
        /// Model as "provider/model_id" (e.g. "anthropic/claude-3" or "glm-5.2").
        model: String,
        /// Save to the global config instead of the repo config.
        #[arg(long)]
        global: bool,
    },
    /// Show or change the config Env selection for this repo (project.env).
    Env {
        /// Env name to select; omit to show the current status.
        name: Option<String>,
        /// Remove the selection instead of setting one.
        #[arg(long, conflicts_with = "name")]
        clear: bool,
        /// Operate on the global Env marker (~/.opencoder/active_env) instead of the repo selection.
        #[arg(long)]
        global: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum SessionSub {
    /// List sessions for the current workdir.
    List,
    /// Show a session's messages.
    Show {
        id: String,
        /// Emit full session state (meta + all message blocks + subagent
        /// tasks) as machine-readable JSON. Enables deep e2e assertions
        /// without coupling to storage internals.
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Delete a session.
    Delete { id: String },
    /// Export a session (with subagent tree) to an opencoder binary file.
    Export {
        id: String,
        /// Output path. Defaults to `<id>.opencoder`.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Import a session from an opencoder binary file.
    Import {
        /// Path to the `.opencoder` bundle file.
        input: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub enum TodosSub {
    /// Validate a prepared TodoSpec without creating sessions or calling a model.
    Validate {
        #[arg(long, value_name = "PATH")]
        file: PathBuf,
    },
    /// Create and execute a prepared TodoSpec workflow.
    Run {
        #[arg(long, value_name = "PATH")]
        file: PathBuf,
        /// Dump a rebuildable filesystem projection after every transition.
        #[arg(long, default_value_t = false)]
        debug: bool,
        /// Emit the final workflow state as single-line compact JSON; default
        /// is pretty-printed JSON — both are jq-parseable, stdout contains
        /// ONLY the JSON document.
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Resume a suspended or interrupted workflow from the Store.
    Resume {
        id: String,
        #[arg(long, default_value_t = false)]
        debug: bool,
        /// Emit the final workflow state as single-line compact JSON; default
        /// is pretty-printed JSON — both are jq-parseable, stdout contains
        /// ONLY the JSON document.
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Show the canonical workflow projection.
    Show {
        id: String,
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Show append-only workflow transition events.
    Events {
        id: String,
        #[arg(long, default_value_t = 0)]
        after: i64,
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// List recent workflows for this workdir.
    List {
        #[arg(long, default_value_t = false)]
        json: bool,
        /// Max workflows to list.
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
    /// Persistently suspend a workflow and cancel active work on next poll.
    Interrupt { id: String },
}

/// Path used to sink TUI logs so they never corrupt the alternate screen.
/// `<data_local_dir>/opencoder/tui.log`. Returns `None` if the data dir is
/// unavailable; the caller then falls back to a temp file (never stdout).
pub fn tui_log_path() -> Option<PathBuf> {
    let mut p = opencoder_core::platform::data_local_dir()?;
    p.push("opencoder");
    p.push("tui.log");
    Some(p)
}

/// Initialise the global tracing subscriber.
/// `file_sink`, when `Some`, directs log output to that file, appended to
/// (never truncated): every process start keeps the previous run's `first
/// frame` / shutdown lines, and two processes sharing one sink no longer
/// overwrite each other's bytes with NUL holes. This is required for the TUI:
/// the alternate screen + raw mode mean any log written to stdout/stderr
/// overlays the interface as garbage text (e.g. the "WARN stream finished
/// early" line). Headless commands pass `None`, in which case logging goes to
/// a best-effort temp file -- never stdout/stderr -- so the subscriber can
/// never corrupt a terminal regardless of context.
pub fn init_logging(verbose: bool, file_sink: Option<&Path>) {
    let default_filter = if verbose {
        "debug"
    } else {
        "opencoder=info,warn"
    };
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter));

    let file = file_sink.and_then(|p| open_log_append(p).ok());
    // Only attempt the temp fallback when the primary sink is unavailable, so
    // the happy path never creates a stray file in the temp dir.
    let temp = file
        .is_none()
        .then(|| open_log_append(&fallback_log_path()).ok())
        .flatten();
    let dest = log_dest(file.is_some(), temp.is_some());
    let writer: Box<dyn std::io::Write + Send> = match dest {
        LogDest::PrimaryFile => Box::new(file.expect("log_dest guarantees file is Some")),
        LogDest::TempFallback => Box::new(temp.expect("log_dest guarantees temp is Some")),
        LogDest::Discard => Box::new(std::io::sink()),
    };
    let _ = tracing_subscriber::fmt()
        .with_writer(std::sync::Mutex::new(writer))
        .with_env_filter(env_filter)
        .with_target(false)
        .try_init();
}

/// Best-effort fallback log file when no primary sink was provided/usable.
fn fallback_log_path() -> PathBuf {
    std::env::temp_dir().join("opencoder-tui.log")
}

/// Open (creating if absent) a log file for appending. Missing parent
/// directories are created first, so a brand-new HOME reaches this sink on
/// its very first start (the `<data_local_dir>/opencoder/` directory is only
/// created later by the store, and without this the TUI would silently fall
/// back to the temp file). An existing parent directory is left untouched.
/// Each line is written with one `write` call under the subscriber's mutex,
/// so appends from several processes interleave at line granularity instead
/// of clobbering.
fn open_log_append(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
}

/// Which log writer strategy to use -- pure decision extracted for testability.
/// Crucially this type can represent ONLY non-tty destinations: stdout/stderr
/// are deliberately unrepresentable so the subscriber can never pollute a
/// terminal (alt-screen corruption).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LogDest {
    PrimaryFile,
    TempFallback,
    Discard,
}

/// Pure decision: given whether the primary file and the temp fallback were
/// opened successfully, pick the best non-tty destination.
pub(crate) fn log_dest(file_ok: bool, temp_ok: bool) -> LogDest {
    if file_ok {
        LogDest::PrimaryFile
    } else if temp_ok {
        LogDest::TempFallback
    } else {
        LogDest::Discard
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_dest_prefers_primary_file() {
        assert_eq!(log_dest(true, true), LogDest::PrimaryFile);
        assert_eq!(log_dest(true, false), LogDest::PrimaryFile);
    }

    #[test]
    fn log_dest_falls_back_to_temp_when_no_primary() {
        assert_eq!(log_dest(false, true), LogDest::TempFallback);
    }

    #[test]
    fn log_dest_discards_only_when_both_unavailable() {
        assert_eq!(log_dest(false, false), LogDest::Discard);
    }

    /// The sink appends: a second open keeps the previous run's bytes (the
    /// `first frame` line of an earlier start must survive the next start).
    #[test]
    fn log_sink_appends_instead_of_truncating() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tui.log");
        {
            use std::io::Write;
            let mut first = open_log_append(&path).unwrap();
            first.write_all(b"first frame in 1ms\n").unwrap();
        }
        {
            use std::io::Write;
            let mut second = open_log_append(&path).unwrap();
            second.write_all(b"first frame in 2ms\n").unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "first frame in 1ms\nfirst frame in 2ms\n");
    }

    /// A fresh HOME has no `<data_local_dir>/opencoder/` yet when logging is
    /// initialised (the store creates it later): the sink must create the parent
    /// itself instead of silently falling back to the temp file.
    #[test]
    fn log_sink_creates_missing_parent_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data/opencoder/tui.log");
        {
            use std::io::Write;
            let mut sink = open_log_append(&path).unwrap();
            sink.write_all(b"first frame in 1ms\n").unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "first frame in 1ms\n"
        );
    }

    // -- `daemon` parse contract -------------------------------------------

    #[test]
    fn daemon_without_a_role_fails_to_parse() {
        // The daemon_mode ArgGroup is required: a bare `daemon` must be
        // rejected at parse time, never fall through to dispatch.
        let res = Cli::try_parse_from(["opencoder", "daemon"]);
        assert!(res.is_err(), "bare `daemon` must fail (exactly-one role)");
    }

    #[test]
    fn daemon_server_only_parses() {
        let cli = Cli::try_parse_from(["opencoder", "daemon", "--server"]).unwrap();
        match cli.command {
            Some(Command::Daemon {
                server,
                client,
                opts,
            }) => {
                assert!(server);
                assert!(!client);
                // Server-only defaults.
                assert_eq!(opts.host, "127.0.0.1");
                assert_eq!(opts.port, 0);
                assert!(opts.web);
                assert!(opts.token.is_none());
            }
            other => panic!("expected Daemon, got {other:?}"),
        }
    }

    #[test]
    fn daemon_client_with_remote_parses() {
        let cli = Cli::try_parse_from([
            "opencoder",
            "daemon",
            "--client",
            "--remote",
            "http://x",
            "--name",
            "gpu-1",
            "--token",
            "TKN",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Daemon {
                server,
                client,
                opts,
            }) => {
                assert!(!server);
                assert!(client);
                assert_eq!(opts.remote.as_deref(), Some("http://x"));
                assert_eq!(opts.name.as_deref(), Some("gpu-1"));
                assert_eq!(opts.token.as_deref(), Some("TKN"));
            }
            other => panic!("expected Daemon, got {other:?}"),
        }
    }

    #[test]
    fn daemon_server_and_client_conflict() {
        // enforced twice: the explicit conflicts_with AND the single-shot group
        let res = Cli::try_parse_from([
            "opencoder",
            "daemon",
            "--server",
            "--client",
            "--remote",
            "u",
        ]);
        assert!(res.is_err(), "--server + --client must fail");
    }

    #[test]
    fn daemon_server_flags_parse_server_tuning() {
        let cli = Cli::try_parse_from([
            "opencoder",
            "daemon",
            "--server",
            "--host",
            "0.0.0.0",
            "--port",
            "9090",
            "--token",
            "abc",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Daemon { opts, .. }) => {
                assert_eq!(opts.host, "0.0.0.0");
                assert_eq!(opts.port, 9090);
                assert_eq!(opts.token.as_deref(), Some("abc"));
            }
            other => panic!("expected Daemon, got {other:?}"),
        }
    }

    #[test]
    fn daemon_client_defaults_leave_name_and_token_unset() {
        // The CLI layer never consults the env: a missing --token parses fine
        // and is enforced at dispatch (resolve_client_token -> run_node gate).
        let a = Cli::try_parse_from(["opencoder", "daemon", "--client", "--remote", "http://x"])
            .unwrap();
        let b = Cli::try_parse_from(["opencoder", "daemon", "--client", "--remote", "http://x"])
            .unwrap();
        match (a.command, b.command) {
            (Some(Command::Daemon { opts: o1, .. }), Some(Command::Daemon { opts: o2, .. })) => {
                assert!(o1.name.is_none() && o2.name.is_none());
                assert!(o1.token.is_none() && o2.token.is_none());
            }
            other => panic!("expected Daemon twice, got {other:?}"),
        }
    }

    #[test]
    fn daemon_resolves_to_the_expected_action() {
        // The pure validator agrees with the parser for its reachable paths.
        assert_eq!(
            daemon::daemon_mode(true, false, None).unwrap(),
            daemon::DaemonAction::Server
        );
        assert_eq!(
            daemon::daemon_mode(false, true, Some("u")).unwrap(),
            daemon::DaemonAction::Client
        );
    }

    // -- `--agent` value parser contract -----------------------------------

    /// Shared lock + file-agent fixture for tests that touch the
    /// process-global agents-root override (see `agent_override::tests`).
    use crate::agent_override::tests::{write_file_agent, OVERRIDE_LOCK};

    #[test]
    fn parse_agent_name_accepts_a_file_agent() {
        use opencoder_core::agent::set_agents_dir_override;
        let dir = tempfile::tempdir().unwrap();
        let _g = OVERRIDE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_agents_dir_override(Some(dir.path().to_path_buf()));
        write_file_agent(dir.path(), "writer", "Writer soul.");
        // Same resolver as the fresh-session path, so a resolvable file
        // agent must clear the parse-time gate.
        assert_eq!(parse_agent_name("writer").unwrap(), "writer");
    }

    #[test]
    fn parse_agent_name_rejects_unknown_names() {
        use opencoder_core::agent::set_agents_dir_override;
        // Point the root at an EMPTY tempdir so the machine's real
        // ~/.opencoder/agents can never leak a name into this test.
        let dir = tempfile::tempdir().unwrap();
        let _g = OVERRIDE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_agents_dir_override(Some(dir.path().to_path_buf()));
        let err = parse_agent_name("no-such-agent").unwrap_err();
        assert!(
            err.contains("unknown agent 'no-such-agent'"),
            "expected unknown-agent rejection, got: {err}"
        );
    }

    #[test]
    fn parse_agent_name_still_accepts_builtins() {
        for name in ["act", "plan", "explore", "build"] {
            assert_eq!(parse_agent_name(name).unwrap(), name);
        }
    }

    #[test]
    fn tui_subcommand_carries_the_global_agent_flag() {
        // `--agent` is a global arg, so `opencoder tui --agent X` parses and
        // main's opts_from_cli can pass it into TuiOpts.
        let cli = Cli::try_parse_from(["opencoder", "tui", "--agent", "plan"]).unwrap();
        assert_eq!(cli.agent.as_deref(), Some("plan"));
        assert!(matches!(cli.command, Some(Command::Tui)));
    }
}

//! `opencoder-cli` — remote management CLI for `opencoder-server`.
//!
//! Wraps the control plane's full HTTP API (health/drain, executions,
//! sessions relay, nodes, DAG, TODO, project, brain, teams, custom agents)
//! plus a `raw` escape hatch that can drive any route verbatim. Stdout is a
//! single JSON document per invocation; human notes go to stderr. Auth is
//! plain Bearer, same token the server and agent binaries use.

pub mod cmd;
pub mod connection;
pub mod ctx;
pub mod http;
pub mod maintenance;
pub mod out;
pub mod sse;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::ctx::Ctx;

#[derive(Parser, Debug)]
#[command(
    name = "opencoder-cli",
    version,
    long_version = opencoder_core::version::VERSION_LONG,
    about = "opencoder fleet control-plane CLI: manage remote Server APIs"
)]
pub struct Cli {
    /// Print machine-readable version, commit and fleet protocol metadata.
    #[arg(long)]
    build_info: bool,
    /// Server base URL (e.g. http://127.0.0.1:8080 or copied Web route like /project, /agent#chat); env OPENCODER_SERVER_URL.
    #[arg(long, global = true)]
    server: Option<String>,
    /// Connection defaults file; otherwise ~/.config/opencoder/ctl.json.
    #[arg(long, global = true, value_name = "PATH")]
    client_config: Option<PathBuf>,
    /// Bearer token; defaults to OPENCODER_SERVER_TOKEN when no token flag is supplied.
    /// Mutually exclusive with --token-file.
    #[arg(long, global = true, conflicts_with = "token_file")]
    token: Option<String>,
    /// Read the Bearer token from a credential file.
    #[arg(long, global = true, value_name = "PATH")]
    token_file: Option<PathBuf>,
    /// Omit credentials when the server has authentication disabled.
    #[arg(long, global = true, conflicts_with_all = ["token", "token_file"])]
    no_auth: bool,
    /// Human-facing notes on stderr (request lines, interrupt info).
    #[arg(short, long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Inspect or back up an embedded Turso database on this machine.
    #[command(subcommand)]
    Storage(maintenance::StorageAction),
    /// Cluster health probe.
    Health,
    /// Readiness probe (honors the frozen drain mode).
    Ready,
    /// Server time.
    Time,
    /// Drain admin: status / freeze / reopen.
    #[command(subcommand)]
    Drain(DrainAction),
    /// Executions: list, create, inspect, command, events, artifacts, ...
    #[command(subcommand)]
    Exec(cmd::executions::ExecCmd),
    /// Sessions (via the control relay): prompt, fork, compact, ...
    #[command(subcommand)]
    Session(cmd::sessions::SessionCmd),
    /// Nodes, models, skills and node-local task admin.
    #[command(subcommand)]
    Nodes(cmd::nodes::NodesCmd),
    /// Node Operators: Linux-user isolation, POSIX ACLs and eBPF L4/L7 policies.
    #[command(subcommand)]
    Operators(cmd::operators::OperatorsCmd),
    /// DAG definitions, dispatch and runs.
    #[command(subcommand)]
    Dag(cmd::dag::DagCmd),
    /// TODO environments, tools, templates and workflow runs.
    #[command(subcommand)]
    Todo(cmd::todo::TodoCmd),
    /// Project tracking: projects (goals), initiatives and TODOs.
    #[command(subcommand)]
    Project(cmd::project::ProjectCmd),
    /// Brain capabilities, search, plans and dispatch.
    #[command(subcommand)]
    Brain(cmd::brain::BrainCmd),
    /// Ontology data, platform capabilities and synchronization.
    Ontology(cmd::ontology::OntologyCmd),
    /// Team definitions.
    #[command(subcommand)]
    Teams(cmd::teams::TeamsCmd),
    /// Versioned custom agents: cards, resources, NFS export.
    #[command(subcommand)]
    Agents(cmd::agents::AgentCmd),
    /// Cron schedules (schedules.json) and their fire history.
    #[command(subcommand)]
    Schedule(cmd::schedule::ScheduleCmd),
    /// Escape hatch: any method + path against the server, verbatim.
    #[command(subcommand)]
    Raw(cmd::raw::RawCmd),
}

#[derive(Subcommand, Debug)]
pub enum DrainAction {
    /// Read the open/frozen status and drained aggregate.
    Status,
    /// Freeze admission (server + nodes).
    Freeze,
    /// Reopen admission.
    Reopen,
}

pub async fn run(cli: Cli) -> anyhow::Result<i32> {
    if cli.build_info {
        println!("{}", opencoder_core::version::build_info_json());
        return Ok(0);
    }
    let Some(command) = cli.command else {
        out::note("no command given; see `opencoder-cli --help`");
        return Ok(64);
    };
    if let Command::Storage(action) = &command {
        return maintenance::run(action).await;
    }
    if let Command::Brain(cmd::brain::BrainCmd::ActivateLocal {
        context,
        config,
        output,
    }) = &command
    {
        return cmd::brain::ontology::activate(context, config, output).await;
    }
    let ctx: Ctx = ctx::resolve(
        cli.client_config.as_deref(),
        cli.server.as_deref(),
        cli.token.as_deref(),
        cli.token_file.clone(),
        cli.no_auth,
        cli.verbose,
    )?;
    match command {
        Command::Storage(_) => unreachable!("local storage command handled before HTTP setup"),
        Command::Health => cmd::system::health(&ctx).await,
        Command::Ready => cmd::system::ready(&ctx).await,
        Command::Time => cmd::system::time(&ctx).await,
        Command::Drain(action) => cmd::system::drain(&ctx, action).await,
        Command::Exec(sub) => cmd::executions::run(&ctx, sub).await,
        Command::Session(sub) => cmd::sessions::run(&ctx, sub).await,
        Command::Nodes(sub) => cmd::nodes::run(&ctx, sub).await,
        Command::Operators(sub) => cmd::operators::run(&ctx, sub).await,
        Command::Dag(sub) => cmd::dag::run(&ctx, sub).await,
        Command::Todo(sub) => cmd::todo::run(&ctx, sub).await,
        Command::Project(sub) => cmd::project::run(&ctx, sub).await,
        Command::Brain(sub) => cmd::brain::run(&ctx, sub).await,
        Command::Ontology(sub) => cmd::ontology::run(&ctx, sub).await,
        Command::Teams(sub) => cmd::teams::run(&ctx, sub).await,
        Command::Agents(sub) => cmd::agents::run(&ctx, sub).await,
        Command::Schedule(sub) => cmd::schedule::run(&ctx, sub).await,
        Command::Raw(sub) => cmd::raw::run(&ctx, sub).await,
    }
}

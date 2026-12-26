//! CLI dispatch for the `config` and `models` subcommands.
//!
//! `config show` / `models` are pure P1 (resolved-config display).
//! `config set` persists the default model: the repo scope by default, the
//! global config with `--global`.
//! `config env` shows or changes the config Env selection: the repo-level
//! `project.env` key by default, the global marker with `--global`.

use std::path::Path;

use anyhow::{anyhow, Context, Result};

use opencoder_core::{
    activate_config_env, clear_repo_config_env, config_env_status, config_env_status_for,
    deactivate_config_env, set_repo_config_env, Config,
};

use crate::session_cmd::current_workdir;
use crate::{Cli, ConfigSub};

/// Dispatch `opencoder config [show | set | env]`.
pub async fn config_dispatch(cli: &Cli, sub: &Option<ConfigSub>) -> Result<()> {
    match sub {
        Some(ConfigSub::Show) | None => {
            let workdir = current_workdir(cli)?;
            let cfg = Config::load(&workdir)?;
            println!("{}", config_show_json(&cfg)?);
            Ok(())
        }
        Some(ConfigSub::Set { model, global }) => {
            let workdir = current_workdir(cli)?;
            let patch = serde_json::json!({ "model": model });
            let path = if *global {
                Config::save_global(&patch).context("failed to persist model to config")?
            } else {
                Config::save(&workdir, &patch).context("failed to persist model to config")?
            };
            let cfg = Config::load(&workdir)?;
            println!(
                "default model \u{2192} {} (provider: {}, id: {})",
                cfg.model,
                cfg.provider_id(),
                cfg.model_id()
            );
            let scope = if *global { "global" } else { "repo" };
            println!("saved ({scope}) \u{2192} {}", path.display());
            Ok(())
        }
        Some(ConfigSub::Env {
            name,
            clear,
            global,
        }) => config_env_dispatch(cli, name, *clear, *global).await,
    }
}

/// Dispatch `opencoder models`.
pub async fn models_dispatch(cli: &Cli) -> Result<()> {
    let workdir = current_workdir(cli)?;
    let cfg = Config::load(&workdir)?;
    print!("{}", models_summary(&cfg));
    Ok(())
}

/// Dispatch `opencoder config env [name] [--clear] [--global]`: apply the
/// operation against the working directory, print the report on stdout and
/// the warning (if any) on stderr.
pub async fn config_env_dispatch(
    cli: &Cli,
    name: &Option<String>,
    clear: bool,
    global: bool,
) -> Result<()> {
    let workdir = current_workdir(cli)?;
    let report = config_env_apply(&workdir, name.as_deref(), clear, global)?;
    println!("{}", report.text);
    if let Some(warning) = report.warning {
        eprintln!("{warning}");
    }
    Ok(())
}

/// What one `config env` operation has to say: `text` is printed on stdout;
/// `warning` (a saved selection naming no loadable Env yet) goes to stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigEnvReport {
    pub text: String,
    pub warning: Option<String>,
}

fn report(text: impl Into<String>) -> ConfigEnvReport {
    ConfigEnvReport {
        text: text.into(),
        warning: None,
    }
}

/// Apply one `config env` operation to `workdir`. All the IO lives here so the
/// command surface is unit-testable without a `Cli`:
///
/// - `clear` + `global`: remove the global marker.
/// - `clear`: remove the repo selection (the global marker applies again). The
///   second line names the repo config file: the one scrubbed, or the one a
///   selection would use when there was nothing to clear (no file is written).
/// - `name` + `global`: activate that Env through the global marker.
/// - `name`: pin the repo selection (`project.env`). The name is validated but
///   the Env need not exist yet; a selection that does not load is reported as
///   a warning, never as a failure.
/// - no arguments: report repo / global / effective Env. An invalid repo
///   selection fails closed, after the global line has been printed.
pub(crate) fn config_env_apply(
    workdir: &Path,
    name: Option<&str>,
    clear: bool,
    global: bool,
) -> Result<ConfigEnvReport> {
    match (clear, global, name) {
        (true, true, _) => {
            deactivate_config_env().context("failed to clear the global Env marker")?;
            Ok(report("global Env \u{2192} none"))
        }
        (true, false, _) => {
            let path =
                clear_repo_config_env(workdir).context("failed to clear the repo Env selection")?;
            Ok(report(format!(
                "repo Env \u{2192} none (unset; the global marker applies again)\nrepo config \u{2192} {}",
                path.display()
            )))
        }
        (false, true, Some(name)) => {
            activate_config_env(name).context("failed to activate the global Env")?;
            Ok(report(format!("global Env \u{2192} {name}")))
        }
        (false, false, Some(name)) => {
            let path = set_repo_config_env(workdir, name)
                .context("failed to persist the repo Env selection")?;
            let warning = Config::load(workdir)
                .err()
                .map(|error| format!("warning: {error:#}"));
            Ok(ConfigEnvReport {
                text: format!(
                    "repo Env \u{2192} {name}\nsaved \u{2192} {}",
                    path.display()
                ),
                warning,
            })
        }
        (false, _, None) => config_env_status_text(workdir),
    }
}

/// `config env` status lines as seen from `workdir`. The global line is
/// printed first on its own because an invalid repo selection (fail closed)
/// is an error, and the user still needs to know which Env the repo would
/// fall back to.
fn config_env_status_text(workdir: &Path) -> Result<ConfigEnvReport> {
    let global_env = config_env_status()
        .context("read the global Env marker")?
        .global_env;
    let global_line = format!("global Env: {}", global_env.as_deref().unwrap_or("none"));
    let status = match config_env_status_for(workdir) {
        Ok(status) => status,
        Err(error) => {
            println!("{global_line}");
            return Err(anyhow!(error).context("repo Env selection is invalid"));
        }
    };
    let mut text = format!(
        "repo Env: {}\n{global_line}\neffective Env: {}",
        status.repo_env.as_deref().unwrap_or("none"),
        status.active.as_deref().unwrap_or("none"),
    );
    if status.stale_marker {
        text.push_str("\nnote: global marker is stale and ignored");
    }
    Ok(report(text))
}

/// Render the `opencoder models` summary as a string. Extracted from
/// `models_dispatch` so the reasoning_effort display path is unit-testable
/// without spawning the binary or a live model.
pub(crate) fn models_summary(cfg: &Config) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "primary      : {}  (provider: {}, id: {})\n",
        cfg.model,
        cfg.provider_id(),
        cfg.model_id()
    ));
    match &cfg.small_model {
        Some(m) => s.push_str(&format!("small_model  : {m}\n")),
        None => s.push_str("small_model  : <unset, falls back to primary>\n"),
    }
    match &cfg.reasoning_effort {
        Some(e) => s.push_str(&format!("thinking     : {e}  (reasoning_effort)\n")),
        None => s.push_str("thinking     : <unset, provider default>\n"),
    }
    match cfg.interleaved_thinking {
        Some(true) => {
            s.push_str("interleave   : on  (reasoning_content round-trip on tool turns)\n")
        }
        Some(false) => s.push_str("interleave   : off\n"),
        None => s.push_str("interleave   : <unset, defaults on>\n"),
    }
    match cfg.multimodal {
        Some(true) => s.push_str("multimodal   : on  (view_image prompt + tool + subagents)\n"),
        Some(false) => s.push_str("multimodal   : off\n"),
        None => s.push_str("multimodal   : <unset, defaults off>\n"),
    }
    match cfg.ultra {
        Some(true) => s.push_str("ultra        : on  (subagent delegation encouraged)\n"),
        Some(false) => s.push_str("ultra        : off\n"),
        None => s.push_str("ultra        : <unset, defaults off>\n"),
    }
    s.push_str(&format!("context_limit: {}\n", cfg.context_limit()));
    s.push_str(&format!(
        "compaction   : auto={} threshold={} reserved={} tail_turns={}\n",
        cfg.compaction.auto,
        cfg.compaction.context_threshold,
        cfg.compaction.reserved,
        cfg.compaction.tail_turns,
    ));
    // List all named providers from the `providers` registry.
    if cfg.providers.is_empty() {
        s.push_str("providers    : <none configured — using legacy `provider` field>\n");
    } else {
        let active = cfg.provider_id();
        let mut names: Vec<&String> = cfg.providers.keys().collect();
        names.sort();
        for name in names {
            let p = &cfg.providers[name];
            let mark = if name == active { "*" } else { " " };
            let model_id = p.model.as_deref().unwrap_or("<no default model>");
            s.push_str(&format!(
                "provider {mark}   : {} | {} | {}\n",
                name, p.base_url, model_id
            ));
        }
    }
    s
}

/// `config show` body: the serialized config with every `api_key` masked
/// (first 4 chars + `***`). Pure (value -> `redact_json` -> pretty string) so
/// the "stdout never carries a full key" contract is unit-testable without
/// spawning the binary.
pub(crate) fn config_show_json(cfg: &Config) -> Result<String> {
    let value = serde_json::to_value(cfg).context("serialize config")?;
    let redacted = opencoder_core::config::redact::redact_json(&value);
    serde_json::to_string_pretty(&redacted).context("serialize config")
}

#[cfg(test)]
mod tests;

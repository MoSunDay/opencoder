//! Round-boundary change queue: a frontend hands over session-only
//! `(mode, model)` picks and persisted config reloads while a turn runs and
//! the runner applies them at the next round boundary. Two drain points
//! guarantee "the next request uses it": right after the in-flight LLM
//! request completes (picks queued while it streamed) and again at the loop
//! top before the next request is built (picks queued during tool execution
//! or the idle drain). The handle is plain shared state, so a frontend never
//! needs the serial worker command channel (which is only drained between
//! turns).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use opencoder_core::{Config, ConfigMode};
use opencoder_llm::ChatStream;

use crate::{runner::SessionEvent, SessionState};

/// One change queued while a turn runs. The runner applies it at one of its
/// two round boundaries (after the in-flight request completes, or right
/// before the next request is built), so that request keeps the model and
/// the generation parameters the display showed when it started, and every
/// later request observes the change.
pub enum RoundBoundary {
    /// A session-only `/model` pick for one mode.
    ModelPick { mode: ConfigMode, model: String },
    /// A persisted `/config` save: the reloaded config plus the client the
    /// frontend built from it (the same construction the worker's
    /// turn-boundary reload performs before mutating anything).
    ConfigReload {
        config: Box<Config>,
        client: Arc<dyn ChatStream>,
    },
}

impl RoundBoundary {
    /// `Some((mode, model))` for a model pick, `None` for a config reload.
    pub fn model_pick(&self) -> Option<(ConfigMode, String)> {
        match self {
            RoundBoundary::ModelPick { mode, model } => Some((*mode, model.clone())),
            RoundBoundary::ConfigReload { .. } => None,
        }
    }

    /// Whether this change is a config reload.
    pub fn is_config_reload(&self) -> bool {
        matches!(self, RoundBoundary::ConfigReload { .. })
    }
}

/// Shared interior-mutable FIFO of round-boundary changes. Cloned to the
/// frontend before [`SessionState`] moves into the runner; pushes are
/// non-blocking and the runner is the only drainer.
#[derive(Clone, Default)]
pub struct ModelSwitchQueue(Arc<Mutex<VecDeque<RoundBoundary>>>);

/// Append one session-only model pick. The runner applies it at the next
/// round boundary (after the in-flight request completes, or before the next
/// request is built).
pub fn queue_model_switch(queue: &ModelSwitchQueue, mode: ConfigMode, model: impl Into<String>) {
    if let Ok(mut pending) = queue.0.lock() {
        pending.push_back(RoundBoundary::ModelPick {
            mode,
            model: model.into(),
        });
    }
}

/// Append one persisted config reload. The runner applies it at the next
/// round boundary (after the current LLM request, or before the next one);
/// `client` must already be built from `config`.
pub fn queue_config_reload(queue: &ModelSwitchQueue, config: Config, client: Arc<dyn ChatStream>) {
    if let Ok(mut pending) = queue.0.lock() {
        pending.push_back(RoundBoundary::ConfigReload {
            config: Box::new(config),
            client,
        });
    }
}

/// Take every pending change in submission order.
pub fn drain_round_boundaries(queue: &ModelSwitchQueue) -> Vec<RoundBoundary> {
    match queue.0.lock() {
        Ok(mut pending) => pending.drain(..).collect(),
        Err(_) => Vec::new(),
    }
}

/// Number of changes not applied yet (model picks plus config reloads).
pub fn pending_model_switches(queue: &ModelSwitchQueue) -> usize {
    queue.0.lock().map(|pending| pending.len()).unwrap_or(0)
}

/// Wire key of a mode (`"shared"` / `"act"` / `"plan"`).
pub fn mode_key(mode: ConfigMode) -> &'static str {
    match mode {
        ConfigMode::Shared => "shared",
        ConfigMode::Act => "act",
        ConfigMode::Plan => "plan",
    }
}

/// Inverse of [`mode_key`]; `None` for any other string.
pub fn mode_from_key(key: &str) -> Option<ConfigMode> {
    match key {
        "shared" => Some(ConfigMode::Shared),
        "act" => Some(ConfigMode::Act),
        "plan" => Some(ConfigMode::Plan),
        _ => None,
    }
}

/// Apply every queued change once an LLM round completed, in submission
/// order; a failed change reports its error and does not stop the ones behind
/// it. Each model pick goes through the same persisted path as an idle
/// `/model` pick: the effective model of the current agent is announced first
/// (`ModelSwitch`, only when it changed), then the pick itself
/// (`ModelOverrideApplied`) so a display surface reconciles the exact mode it
/// landed in. Each config reload goes through the same rule as the worker's
/// turn-boundary `reload_config` and is reported through
/// `ConfigReloadApplied`.
pub(crate) async fn apply_queued_model_switches(
    session: &mut SessionState,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
) {
    for boundary in drain_round_boundaries(&session.model_switch_queue) {
        match boundary {
            RoundBoundary::ModelPick { mode, model } => {
                apply_model_pick(session, on_event, mode, model).await;
            }
            RoundBoundary::ConfigReload { config, client } => {
                apply_config_reload(session, on_event, *config, client).await;
            }
        }
    }
}

async fn apply_model_pick(
    session: &mut SessionState,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    mode: ConfigMode,
    model: String,
) {
    let result = session.set_mode_model_override(mode, model.clone()).await;
    if let Some(event) = session.take_model_switch() {
        on_event(event);
    }
    let error = result.err().map(|error| format!("{error:#}"));
    on_event(SessionEvent::ModelOverrideApplied {
        mode: mode_key(mode).to_string(),
        model,
        error,
    });
}

/// Same rule as the worker's turn-boundary `reload_config`: when the durable
/// Shared base moved it is persisted first, and a Store failure changes
/// nothing in the runtime — only the error is reported. MCP servers are
/// deliberately not reconciled here (tools are about to execute); the turn
/// boundary does that.
async fn apply_config_reload(
    session: &mut SessionState,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    config: Config,
    client: Arc<dyn ChatStream>,
) {
    let previous = session.effective_model();
    if config.model != session.config.model {
        if let Err(error) = session.set_shared_model(config.model.clone()).await {
            on_event(SessionEvent::ConfigReloadApplied {
                error: Some(format!("{error:#}")),
            });
            return;
        }
    }
    session.apply_config_reload(config, client);
    // `apply_config_reload` resets the model-switch ledger (like the worker
    // path), so the effective model change is compared by hand.
    if session.effective_model() != previous {
        on_event(SessionEvent::ModelSwitch(
            session.effective_config().model_id().into(),
        ));
    }
    on_event(SessionEvent::ConfigReloadApplied { error: None });
}

#[cfg(test)]
#[path = "model_switch_tests.rs"]
mod tests;

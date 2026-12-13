use crate::Worker;
use anyhow::Result;
use opencoder_core::{harness::Harness, Config};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

/// Replaying this step completes interrupted initialization without resetting
/// a started Codex thread or its pinned Server settings.
pub(super) async fn ensure(
    worker: &Worker,
    id: &str,
    agent: &str,
    input: &Value,
    config: &Config,
    how_append: Option<&str>,
    operator_home: Option<(&Path, crate::operations::operator_env::OperatorEnvKind)>,
) -> Result<()> {
    let selection = input
        .get("harness")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?;
    let mut envs = launch_environment(input, how_append, operator_home, config.operator.access)?;
    let mut identity = None;
    if let Some(record) = worker.inner.journal.lock().await.get(id).await? {
        envs.extend(crate::brain::workspace::envs(&record)?);
        // Operator executions provisioned a dedicated Linux account at
        // creation; re-attach it so later phases can drop privileges.
        identity = record
            .annotations
            .get("operator_identity")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
    }
    opencoder_core::agent::scope::with_root(
        config.agent.agents_dir.clone(),
        opencoder_session::harness::initialize(
            worker.inner.state.store.as_ref(),
            id,
            agent,
            selection,
            envs,
        ),
    )
    .await?;
    let mut runtime = worker
        .inner
        .state
        .store
        .harness_runtime(id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("session harness initialization was not persisted"))?;
    if runtime.harness == Harness::Codex {
        opencoder_core::harness::pin_agent_settings(&mut runtime, config, agent)
            .map_err(anyhow::Error::msg)?;
        if runtime.codex.is_none()
            && runtime.thread_id.is_none()
            && runtime.last_input_id.is_none()
            && runtime.model.is_none()
        {
            runtime.model = input["model"].as_str().map(str::to_owned);
        }
    }
    if let Some(literal) = input["literal_mentions"].as_bool() {
        runtime.literal_mentions = literal;
    }
    if runtime.run_as.is_none() {
        runtime.run_as = identity;
    }
    worker
        .inner
        .state
        .store
        .set_harness_runtime(id, &runtime)
        .await
}

fn launch_environment(
    input: &Value,
    how_append: Option<&str>,
    operator_home: Option<(&Path, crate::operations::operator_env::OperatorEnvKind)>,
    access: opencoder_core::config::OperatorAccessMode,
) -> Result<BTreeMap<String, String>> {
    let mut envs: BTreeMap<String, String> = input
        .get("envs")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?
        .unwrap_or_default();
    if let Some(text) = how_append {
        envs.extend(opencoder_agents::resources::how_append::env_pairs(Some(
            text,
        )));
    }
    // Frozen operator HOME wins over user and managed environment values;
    // the tier's TMPDIR rides along (read-only runs get none).
    if let Some((home, env_kind)) = operator_home {
        envs.extend(crate::operations::operator_env::env_pairs_for_kind(
            home, access, env_kind,
        ));
    }
    Ok(envs)
}

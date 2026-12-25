//! Lightweight Ontology summary attachment for `GET /api/project/overview`.

use super::load_snapshots;
use crate::api::project::ontology_conflicts::{
    build_overview_summaries, AnalysisInput, ChangeSummary, ConflictOptions,
};
use crate::AppState;
use opencoder_store::project::ontology_changes::DEFAULT_ONTOLOGY_ENV;
use opencoder_store::{ProjectGoalRecord, ProjectInitiativeRecord};
use serde_json::{json, Value};
use std::collections::HashMap;

/// Attach lightweight `ontology_summary` onto every goal and initiative in `/api/project/overview`,
/// reusing already-fetched `goals` and `initiatives` so zero duplicate Turso reads are issued.
pub async fn attach_overview_summaries_with_records(
    state: &AppState,
    overview: &mut Value,
    goals: &[ProjectGoalRecord],
    initiatives: &[ProjectInitiativeRecord],
) {
    let (changes, skips) = match tokio::try_join!(
        state.projects.list_ontology_changes(None),
        state.projects.list_ontology_skips(None),
    ) {
        Ok(tuple) => tuple,
        Err(_) => return,
    };
    let (snapshots, ontology_available) = if changes.is_empty() {
        (HashMap::new(), state.ontology.is_some())
    } else {
        load_snapshots(state, &changes, &[DEFAULT_ONTOLOGY_ENV.to_owned()])
            .await
            .unwrap_or_default()
    };
    let input = AnalysisInput {
        goals,
        initiatives,
        changes: &changes,
        skips: &skips,
        snapshots: &snapshots,
        ontology_available,
        options: ConflictOptions {
            include_archived: false,
            include_adjacent: true,
        },
    };
    let summaries = build_overview_summaries(&input);
    let default_summary = ChangeSummary::default();
    if let Some(goal_rows) = overview.get_mut("goals").and_then(Value::as_array_mut) {
        for g in goal_rows {
            if let Some(id) = g.get("id").and_then(Value::as_str).map(str::to_owned) {
                g["ontology_summary"] = json!(summaries.goals.get(&id).unwrap_or(&default_summary));
            }
            if let Some(inits) = g.get_mut("initiatives").and_then(Value::as_array_mut) {
                for init in inits {
                    if let Some(id) = init.get("id").and_then(Value::as_str).map(str::to_owned) {
                        init["ontology_summary"] =
                            json!(summaries.initiatives.get(&id).unwrap_or(&default_summary));
                    }
                }
            }
        }
    }
    if let Some(standalone) = overview
        .get_mut("standalone_initiatives")
        .and_then(Value::as_array_mut)
    {
        for init in standalone {
            if let Some(id) = init.get("id").and_then(Value::as_str).map(str::to_owned) {
                init["ontology_summary"] =
                    json!(summaries.initiatives.get(&id).unwrap_or(&default_summary));
            }
        }
    }
}

/// Backward-compatible wrapper when callers did not pre-fetch `goals`/`initiatives`.
pub async fn attach_overview_summaries(state: &AppState, overview: &mut Value) {
    let (goals, initiatives) = match tokio::try_join!(
        state.projects.list_goals(),
        state.projects.list_initiatives(None),
    ) {
        Ok(tuple) => tuple,
        Err(_) => return,
    };
    attach_overview_summaries_with_records(state, overview, &goals, &initiatives).await;
}

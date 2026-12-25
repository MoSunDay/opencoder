//! CLI mappings for Project/Initiative Ontology change tracking and conflict checks.

use anyhow::Result;
use clap::Subcommand;

use crate::cmd::raw::parse_body;
use crate::http::{urlencode, RequestPlan};

fn required_body(raw: &str) -> Result<serde_json::Value> {
    parse_body(Some(raw))?.ok_or_else(|| anyhow::anyhow!("required --json body is empty"))
}

#[derive(Subcommand, Debug)]
pub enum OntologyConflictsCmd {
    /// GET /api/project/ontology-conflicts — list active Ontology change conflicts across projects/initiatives.
    List {
        /// Restrict conflicts involving this goal id.
        #[arg(long)]
        goal: Option<String>,
        /// Restrict conflicts involving this initiative id.
        #[arg(long)]
        initiative: Option<String>,
        /// Restrict to a specific Ontology environment key (e.g. debug).
        #[arg(long)]
        env: Option<String>,
        /// Include archived projects in conflict detection.
        #[arg(long)]
        include_archived: bool,
        /// Disable adjacent non-directory dependency conflict detection.
        #[arg(long)]
        no_adjacent: bool,
    },
    /// POST /api/project/ontology-conflicts/check — dry-run preflight conflict check before recording.
    Check {
        /// Body: inline JSON or @file (`{"items":[{"target_kind","target_id","action",...}],...}`).
        #[arg(long)]
        json: String,
    },
}

pub fn scope_changes_plan(
    collection: &str,
    id: &str,
    include_archived: bool,
    no_adjacent: bool,
) -> RequestPlan {
    let mut req = RequestPlan::get(format!(
        "/api/project/{collection}/{}/ontology-changes",
        urlencode(id)
    ));
    if include_archived {
        req = req.with("include_archived", "true");
    }
    if no_adjacent {
        req = req.with("include_adjacent", "false");
    }
    req
}

pub fn scope_record_plan(collection: &str, id: &str, json: &str) -> Result<RequestPlan> {
    Ok(RequestPlan::post(format!(
        "/api/project/{collection}/{}/ontology-changes",
        urlencode(id)
    ))
    .with_body(required_body(json)?))
}

pub fn scope_remove_plan(collection: &str, id: &str, change_id: &str) -> RequestPlan {
    RequestPlan::delete(format!(
        "/api/project/{collection}/{}/ontology-changes/{}",
        urlencode(id),
        urlencode(change_id)
    ))
}

pub fn scope_skip_plan(collection: &str, id: &str, undo: bool, note: Option<&str>) -> RequestPlan {
    RequestPlan::put(format!(
        "/api/project/{collection}/{}/ontology-status",
        urlencode(id)
    ))
    .with_body(serde_json::json!({
        "skipped": !undo,
        "note": note.unwrap_or(""),
    }))
}

pub fn plan_conflicts(sub: &OntologyConflictsCmd) -> Result<RequestPlan> {
    Ok(match sub {
        OntologyConflictsCmd::List {
            goal,
            initiative,
            env,
            include_archived,
            no_adjacent,
        } => {
            let mut req = RequestPlan::get("/api/project/ontology-conflicts")
                .with_opt("goal_id", goal.clone())
                .with_opt("initiative_id", initiative.clone())
                .with_opt("env_key", env.clone());
            if *include_archived {
                req = req.with("include_archived", "true");
            }
            if *no_adjacent {
                req = req.with("include_adjacent", "false");
            }
            req
        }
        OntologyConflictsCmd::Check { json } => {
            RequestPlan::post("/api/project/ontology-conflicts/check")
                .with_body(required_body(json)?)
        }
    })
}

//! `project` domain: user-curated goal → initiative → todo tracking with
//! per-todo plan/execute runs. CRUD uses pure `plan()` mappings; summary
//! collection reads the native evidence through the shared HTTP transport.

pub mod comments;
pub mod context;
pub mod conversation;
pub mod files;
pub mod ontology;
pub mod summary;
pub mod tags;

use anyhow::Result;
use clap::Subcommand;

use crate::cmd::exec_plan;
use crate::cmd::raw::parse_body;
use crate::ctx::Ctx;
use crate::http::RequestPlan;

/// Parse a required `--json` value (inline JSON or `@file`). A required
/// flag that somehow yields no body is a caller bug, not a silent skip.
fn required_body(raw: &str) -> Result<serde_json::Value> {
    parse_body(Some(raw))?.ok_or_else(|| anyhow::anyhow!("required --json body is empty"))
}

#[derive(Subcommand, Debug)]
pub enum ProjectCmd {
    /// Minimal directory of users available as project owners or followers.
    People,
    /// GET /api/project/overview — nested goals→initiatives→todos snapshot.
    Overview,
    /// Project and initiative tag definitions.
    #[command(subcommand)]
    Tags(tags::TagsCmd),
    /// Goal records.
    #[command(subcommand)]
    Goals(GoalsCmd),
    /// Initiatives grouped under goals.
    #[command(subcommand)]
    Initiatives(InitiativesCmd),
    /// Todo lifecycle, plan/execute dispatch and run history.
    #[command(subcommand)]
    Todos(TodosCmd),
    /// Inspect or preflight Ontology change conflicts across projects and initiatives.
    #[command(subcommand)]
    OntologyConflicts(ontology::OntologyConflictsCmd),
}

#[derive(Subcommand, Debug)]
pub enum GoalsCmd {
    /// Read the latest ten summary versions.
    SummaryVersions { id: String },
    /// Restore a retained summary as a new version.
    SummaryRestore { id: String, version: i64 },
    /// Read all progress and evidence needed to author the current summary.
    SummaryContext { id: String },
    /// Fetch one record.
    Get { id: String },
    /// GET /api/project/goals — all goals, sort then created_at order.
    List,
    /// POST /api/project/goals — {"title","detail_md"?,"sort"?}.
    Create {
        /// Body: inline JSON or @file.
        #[arg(long)]
        json: String,
    },
    /// PATCH /api/project/goals/{id} — partial record update.
    Patch {
        id: String,
        /// Body: inline JSON or @file.
        #[arg(long)]
        json: String,
    },
    /// DELETE /api/project/goals/{id}.
    Delete { id: String },
    /// GET /api/project/goals/{id}/ontology-changes — inspect changed Ontology entities/relationships and conflicts.
    OntologyChanges {
        id: String,
        #[arg(long)]
        include_archived: bool,
        #[arg(long)]
        no_adjacent: bool,
    },
    /// POST /api/project/goals/{id}/ontology-changes — record Ontology entity/relationship changes.
    OntologyRecord {
        id: String,
        /// Body: inline JSON or @file.
        #[arg(long)]
        json: String,
    },
    /// DELETE /api/project/goals/{id}/ontology-changes/{change_id}.
    OntologyRemove { id: String, change_id: String },
    /// PUT /api/project/goals/{id}/ontology-status — mark or unmark a goal as skipping Ontology entry.
    OntologySkip {
        id: String,
        /// Clear the skipped status instead of marking skipped.
        #[arg(long)]
        undo: bool,
        /// Optional reason note for skipping Ontology entry.
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum InitiativesCmd {
    /// Read the latest ten summary versions.
    SummaryVersions { id: String },
    /// Restore a retained summary as a new version.
    SummaryRestore { id: String, version: i64 },
    /// Read all progress and evidence needed to author the current summary.
    SummaryContext { id: String },
    /// Fetch one record.
    Get { id: String },
    /// GET /api/project/initiatives — one goal's initiatives via --goal,
    /// or across all goals when absent.
    List {
        /// Filter by goal id (goal_id query param).
        #[arg(long)]
        goal: Option<String>,
    },
    /// POST /api/project/initiatives — {"goal_id","title","detail_md"?,"sort"?}.
    Create {
        /// Body: inline JSON or @file.
        #[arg(long)]
        json: String,
    },
    /// PATCH /api/project/initiatives/{id}.
    Patch {
        id: String,
        /// Body: inline JSON or @file.
        #[arg(long)]
        json: String,
    },
    /// DELETE /api/project/initiatives/{id}.
    Delete { id: String },
    /// GET /api/project/initiatives/{id}/ontology-changes — inspect changed Ontology entities/relationships and conflicts.
    OntologyChanges {
        id: String,
        #[arg(long)]
        include_archived: bool,
        #[arg(long)]
        no_adjacent: bool,
    },
    /// POST /api/project/initiatives/{id}/ontology-changes — record Ontology entity/relationship changes.
    OntologyRecord {
        id: String,
        /// Body: inline JSON or @file.
        #[arg(long)]
        json: String,
    },
    /// DELETE /api/project/initiatives/{id}/ontology-changes/{change_id}.
    OntologyRemove { id: String, change_id: String },
    /// PUT /api/project/initiatives/{id}/ontology-status — mark or unmark an initiative as skipping Ontology entry.
    OntologySkip {
        id: String,
        /// Clear the skipped status instead of marking skipped.
        #[arg(long)]
        undo: bool,
        /// Optional reason note for skipping Ontology entry.
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum TodosCmd {
    /// Upload, list, download or delete handoff files.
    #[command(subcommand)]
    Files(files::FilesCmd),
    /// Read, add, edit or delete TODO notes with preserved signatures.
    #[command(subcommand)]
    Comments(comments::CommentsCmd),
    /// Fetch a TODO including its selected tags and capability.
    Get { id: String },
    /// Read TODO notes and full native evidence for all linked executions.
    Context(context::Options),
    /// Move/reorder a board lane: {initiative_id,board_status,ids}.
    Reorder {
        #[arg(long)]
        json: String,
    },
    /// Continue or guide this TODO's Agent/Operator conversation.
    Prompt(conversation::Prompt),
    /// Read the linked conversation with native pagination.
    Messages(conversation::Messages),
    /// Follow native execution events, resuming after a sequence.
    Events(conversation::Events),
    /// Read the current result from its owning node.
    Result(conversation::Target),
    /// Interrupt the linked conversation.
    Interrupt(conversation::Target),
    /// GET /api/project/todos — one initiative's todos via --initiative,
    /// or every todo (backlog included) when absent.
    List {
        /// Filter by initiative id (initiative_id query param).
        #[arg(long)]
        initiative: Option<String>,
    },
    /// POST /api/project/todos — {"title","draft","initiative_id"?,"agent"?,
    /// "executor_kind"?,"executor_ref"?,"executor_spec"?}.
    Create {
        /// Body: inline JSON or @file.
        #[arg(long)]
        json: String,
    },
    /// PATCH /api/project/todos/{id}.
    Patch {
        id: String,
        /// Body: inline JSON or @file.
        #[arg(long)]
        json: String,
    },
    /// DELETE /api/project/todos/{id}.
    Delete { id: String },
    /// List the capability/execution references attached to this TODO.
    Links { id: String },
    /// Attach an existing execution, including the operator's current session.
    Attach {
        id: String,
        execution_id: String,
        #[arg(long)]
        capability_id: Option<String>,
    },
    /// Remove a reference without cancelling or deleting its execution.
    Detach { id: String, execution_id: String },
    /// Dispatch a registered capability and attach the admitted execution.
    /// Body: {"execution_id","capability_id","input"?,"node_id"?}.
    Dispatch {
        id: String,
        #[arg(long)]
        json: String,
    },
    /// POST /api/project/todos/{id}/plan — spawn a plan run (202 + run_id).
    Plan {
        id: String,
        /// Optional input object; may carry "run_id" to resume a prior run.
        #[arg(long)]
        json: Option<String>,
    },
    /// POST /api/project/todos/{id}/execute — drive the todo's current
    /// plan in a new-or-resumed session (202 + run_id).
    Execute {
        id: String,
        /// Optional input object; may carry "run_id" to resume a prior run.
        #[arg(long)]
        json: Option<String>,
    },
    /// GET /api/project/todos/{id}/runs — run history, newest version
    /// first (20 per page).
    Runs {
        id: String,
        /// Page cursor: only runs with version < this value.
        #[arg(long)]
        before_version: Option<i64>,
    },
    /// POST /api/project/runs/{id}/cancel — idempotent cancel of a run.
    CancelRun { id: String },
}

pub fn plan(sub: &ProjectCmd) -> Result<RequestPlan> {
    Ok(match sub {
        ProjectCmd::People => RequestPlan::get("/api/project/people"),
        ProjectCmd::Tags(sub) => tags::plan(sub)?,
        ProjectCmd::Overview => RequestPlan::get("/api/project/overview"),
        ProjectCmd::Goals(sub) => plan_goals(sub)?,
        ProjectCmd::Initiatives(sub) => plan_initiatives(sub)?,
        ProjectCmd::Todos(sub) => plan_todos(sub)?,
        ProjectCmd::OntologyConflicts(sub) => ontology::plan_conflicts(sub)?,
    })
}

fn plan_goals(sub: &GoalsCmd) -> Result<RequestPlan> {
    Ok(match sub {
        GoalsCmd::SummaryVersions { id } => summary::versions_plan("goals", id),
        GoalsCmd::SummaryRestore { id, version } => summary::restore_plan("goals", id, *version)?,
        GoalsCmd::SummaryContext { .. } => {
            anyhow::bail!("summary-context uses multiple read requests")
        }
        GoalsCmd::Get { id } => {
            RequestPlan::get(format!("/api/project/goals/{}", crate::http::urlencode(id)))
        }
        GoalsCmd::List => RequestPlan::get("/api/project/goals"),
        GoalsCmd::Create { json } => {
            RequestPlan::post("/api/project/goals").with_body(required_body(json)?)
        }
        GoalsCmd::Patch { id, json } => {
            RequestPlan::patch(format!("/api/project/goals/{id}")).with_body(required_body(json)?)
        }
        GoalsCmd::Delete { id } => RequestPlan::delete(format!("/api/project/goals/{id}")),
        GoalsCmd::OntologyChanges {
            id,
            include_archived,
            no_adjacent,
        } => ontology::scope_changes_plan("goals", id, *include_archived, *no_adjacent),
        GoalsCmd::OntologyRecord { id, json } => ontology::scope_record_plan("goals", id, json)?,
        GoalsCmd::OntologyRemove { id, change_id } => {
            ontology::scope_remove_plan("goals", id, change_id)
        }
        GoalsCmd::OntologySkip { id, undo, note } => {
            ontology::scope_skip_plan("goals", id, *undo, note.as_deref())
        }
    })
}

fn plan_initiatives(sub: &InitiativesCmd) -> Result<RequestPlan> {
    Ok(match sub {
        InitiativesCmd::SummaryVersions { id } => summary::versions_plan("initiatives", id),
        InitiativesCmd::SummaryRestore { id, version } => {
            summary::restore_plan("initiatives", id, *version)?
        }
        InitiativesCmd::SummaryContext { .. } => {
            anyhow::bail!("summary-context uses multiple read requests")
        }
        InitiativesCmd::Get { id } => RequestPlan::get(format!(
            "/api/project/initiatives/{}",
            crate::http::urlencode(id)
        )),
        InitiativesCmd::List { goal } => {
            RequestPlan::get("/api/project/initiatives").with_opt("goal_id", goal.clone())
        }
        InitiativesCmd::Create { json } => {
            RequestPlan::post("/api/project/initiatives").with_body(required_body(json)?)
        }
        InitiativesCmd::Patch { id, json } => {
            RequestPlan::patch(format!("/api/project/initiatives/{id}"))
                .with_body(required_body(json)?)
        }
        InitiativesCmd::Delete { id } => {
            RequestPlan::delete(format!("/api/project/initiatives/{id}"))
        }
        InitiativesCmd::OntologyChanges {
            id,
            include_archived,
            no_adjacent,
        } => ontology::scope_changes_plan("initiatives", id, *include_archived, *no_adjacent),
        InitiativesCmd::OntologyRecord { id, json } => {
            ontology::scope_record_plan("initiatives", id, json)?
        }
        InitiativesCmd::OntologyRemove { id, change_id } => {
            ontology::scope_remove_plan("initiatives", id, change_id)
        }
        InitiativesCmd::OntologySkip { id, undo, note } => {
            ontology::scope_skip_plan("initiatives", id, *undo, note.as_deref())
        }
    })
}

fn plan_todos(sub: &TodosCmd) -> Result<RequestPlan> {
    Ok(match sub {
        TodosCmd::Files(command) => files::plan(command)?,
        TodosCmd::Comments(command) => comments::plan(command)?,
        TodosCmd::Get { id } => {
            RequestPlan::get(format!("/api/project/todos/{}", crate::http::urlencode(id)))
        }
        TodosCmd::Reorder { json } => {
            RequestPlan::put("/api/project/todos/order").with_body(required_body(json)?)
        }
        TodosCmd::Prompt(_)
        | TodosCmd::Context(_)
        | TodosCmd::Messages(_)
        | TodosCmd::Events(_)
        | TodosCmd::Result(_)
        | TodosCmd::Interrupt(_) => {
            anyhow::bail!("conversation commands resolve the TODO execution before planning")
        }
        TodosCmd::List { initiative } => {
            RequestPlan::get("/api/project/todos").with_opt("initiative_id", initiative.clone())
        }
        TodosCmd::Create { json } => {
            RequestPlan::post("/api/project/todos").with_body(required_body(json)?)
        }
        TodosCmd::Patch { id, json } => {
            RequestPlan::patch(format!("/api/project/todos/{id}")).with_body(required_body(json)?)
        }
        TodosCmd::Delete { id } => RequestPlan::delete(format!("/api/project/todos/{id}")),
        TodosCmd::Links { id } => RequestPlan::get(format!(
            "/api/project/todos/{}/executions",
            crate::http::urlencode(id)
        )),
        TodosCmd::Attach {
            id,
            execution_id,
            capability_id,
        } => RequestPlan::post(format!(
            "/api/project/todos/{}/executions",
            crate::http::urlencode(id)
        ))
        .with_body(serde_json::json!({"execution_id":execution_id,"capability_id":capability_id})),
        TodosCmd::Detach { id, execution_id } => RequestPlan::delete(format!(
            "/api/project/todos/{}/executions/{}",
            crate::http::urlencode(id),
            crate::http::urlencode(execution_id)
        )),
        TodosCmd::Dispatch { id, json } => RequestPlan::post(format!(
            "/api/project/todos/{}/dispatch",
            crate::http::urlencode(id)
        ))
        .with_body(required_body(json)?),
        TodosCmd::Plan { id, json } => RequestPlan::post(format!("/api/project/todos/{id}/plan"))
            .with_opt_body(parse_body(json.as_deref())?),
        TodosCmd::Execute { id, json } => {
            RequestPlan::post(format!("/api/project/todos/{id}/execute"))
                .with_opt_body(parse_body(json.as_deref())?)
        }
        TodosCmd::Runs { id, before_version } => {
            RequestPlan::get(format!("/api/project/todos/{id}/runs")).with_opt(
                "before_version",
                before_version.map(|version| version.to_string()),
            )
        }
        TodosCmd::CancelRun { id } => RequestPlan::post(format!("/api/project/runs/{id}/cancel")),
    })
}

pub async fn run(ctx: &Ctx, sub: ProjectCmd) -> Result<i32> {
    match &sub {
        ProjectCmd::Goals(GoalsCmd::SummaryContext { id }) => {
            return summary::run(ctx, "project", id).await
        }
        ProjectCmd::Initiatives(InitiativesCmd::SummaryContext { id }) => {
            return summary::run(ctx, "initiative", id).await
        }
        _ => {}
    }
    if let ProjectCmd::Todos(command) = &sub {
        match command {
            TodosCmd::Files(command) => return files::run(ctx, command).await,
            TodosCmd::Context(args) => return context::run(ctx, args).await,
            TodosCmd::Prompt(args) => {
                return conversation::run(
                    ctx,
                    &args.target,
                    "prompt",
                    Some(required_body(&args.json)?),
                    vec![],
                )
                .await
            }
            TodosCmd::Messages(args) => {
                let mut query = vec![];
                if let Some(seq) = args.after_seq {
                    query.push(("seq", seq.to_string()));
                }
                if let Some(offset) = args.message_offset {
                    query.push(("offset", offset.to_string()));
                }
                return conversation::run(ctx, &args.target, "messages", None, query).await;
            }
            TodosCmd::Events(args) => {
                return conversation::run(
                    ctx,
                    &args.target,
                    "events",
                    None,
                    vec![("after", args.after.to_string())],
                )
                .await
            }
            TodosCmd::Result(target) => {
                return conversation::run(ctx, target, "result", None, vec![]).await
            }
            TodosCmd::Interrupt(target) => {
                return conversation::run(ctx, target, "interrupt", None, vec![]).await
            }
            _ => {}
        }
    }
    exec_plan(ctx, plan(&sub)?).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn required_body_accepts_inline_and_at_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("goal.json");
        std::fs::write(&file, r#"{"title":"ship"}"#).unwrap();
        assert_eq!(
            required_body(r#"{"title":"x"}"#).unwrap(),
            json!({"title": "x"})
        );
        assert_eq!(
            required_body(format!("@{}", file.display()).as_str()).unwrap(),
            json!({"title": "ship"})
        );
        assert!(required_body("nope").is_err());
    }

    #[test]
    fn project_capability_tools_link_existing_sessions_and_dispatch_with_stable_ids() {
        let attach = plan_todos(&TodosCmd::Attach {
            id: "t1".into(),
            execution_id: "operator-existing".into(),
            capability_id: None,
        })
        .unwrap();
        assert_eq!(attach.path, "/api/project/todos/t1/executions");
        assert_eq!(attach.body.unwrap()["execution_id"], "operator-existing");
        assert_eq!(
            plan_todos(&TodosCmd::Links { id: "t1".into() })
                .unwrap()
                .method,
            reqwest::Method::GET
        );
        assert_eq!(
            plan_todos(&TodosCmd::Detach {
                id: "t1".into(),
                execution_id: "operator-existing".into()
            })
            .unwrap()
            .method,
            reqwest::Method::DELETE
        );
        let dispatch = plan_todos(&TodosCmd::Dispatch {
            id: "t1".into(),
            json:
                r#"{"execution_id":"agent-stable","capability_id":"cap","input":{"prompt":"task"}}"#
                    .into(),
        })
        .unwrap();
        assert_eq!(dispatch.path, "/api/project/todos/t1/dispatch");
        assert_eq!(dispatch.body.unwrap()["execution_id"], "agent-stable");
        assert!(plan_todos(&TodosCmd::Dispatch {
            id: "t1".into(),
            json: "invalid".into()
        })
        .is_err());
    }

    #[test]
    fn todo_run_routes_map() {
        let plan = plan_todos(&TodosCmd::Runs {
            id: "t1".into(),
            before_version: Some(7),
        })
        .unwrap();
        assert_eq!(plan.path, "/api/project/todos/t1/runs");
        assert_eq!(
            plan.query,
            vec![("before_version".to_owned(), "7".to_owned())]
        );

        let plan = plan_todos(&TodosCmd::CancelRun { id: "r9".into() }).unwrap();
        assert_eq!(plan.method, reqwest::Method::POST);
        assert_eq!(plan.path, "/api/project/runs/r9/cancel");
        assert!(plan.body.is_none());
    }

    #[test]
    fn ontology_skip_routes_map_for_goals_and_initiatives() {
        let skip_goal = plan_goals(&GoalsCmd::OntologySkip {
            id: "g1".into(),
            undo: false,
            note: Some("docs only".into()),
        })
        .unwrap();
        assert_eq!(skip_goal.method, reqwest::Method::PUT);
        assert_eq!(skip_goal.path, "/api/project/goals/g1/ontology-status");
        assert_eq!(
            skip_goal.body.unwrap(),
            serde_json::json!({"skipped": true, "note": "docs only"})
        );

        let undo_init = plan_initiatives(&InitiativesCmd::OntologySkip {
            id: "i1".into(),
            undo: true,
            note: None,
        })
        .unwrap();
        assert_eq!(undo_init.method, reqwest::Method::PUT);
        assert_eq!(
            undo_init.path,
            "/api/project/initiatives/i1/ontology-status"
        );
        assert_eq!(
            undo_init.body.unwrap(),
            serde_json::json!({"skipped": false, "note": ""})
        );
    }
}

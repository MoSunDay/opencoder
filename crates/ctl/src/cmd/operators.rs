//! Node-scoped Operator lifecycle & eBPF L4/L7 isolation administration:
//!
//! * `GET /api/operators` — list all Operators across the fleet;
//! * `GET /api/nodes/{node}/operators` — list Operators on one node;
//! * `GET /api/nodes/{node}/operators/{op}` — inspect one Operator by ID or name;
//! * `POST /api/nodes/{node}/operators` — create an isolated Linux-user Operator;
//! * `PATCH /api/nodes/{node}/operators/{op}` — hot-update POSIX ACL / eBPF rules;
//! * `DELETE /api/nodes/{node}/operators/{op}[?purge_home=true]` — revoke & remove;
//! * `GET /api/nodes/{node}/operators/{op}/status` — live node eBPF & audit telemetry.

use anyhow::Result;
use clap::Subcommand;

use crate::cmd::exec_plan;
use crate::cmd::raw::parse_body;
use crate::ctx::Ctx;
use crate::http::{urlencode, RequestPlan};

#[derive(Subcommand, Debug)]
pub enum OperatorsCmd {
    /// List Operators across the fleet, or scoped to one node (`--node`).
    List {
        /// Optional node id; when set, calls `GET /api/nodes/{node}/operators`.
        #[arg(long, value_name = "NODE")]
        node: Option<String>,
    },
    /// Inspect one Operator on a node by ID or name.
    Get {
        /// Owning node id.
        node: String,
        /// Operator id or name (e.g. `root` or `op-...`).
        op: String,
    },
    /// Create a new isolated Operator on a node from a JSON spec (`--json`).
    Create {
        /// Owning node id.
        node: String,
        /// Request body: inline JSON or `@spec.json`.
        #[arg(long, required = true)]
        json: String,
    },
    /// Hot-update an Operator's ACL path grants, eBPF L4/L7 policy, or enabled flag.
    Patch {
        /// Owning node id.
        node: String,
        /// Operator id or name.
        op: String,
        /// Patch body: inline JSON or `@patch.json`.
        #[arg(long, required = true)]
        json: String,
    },
    /// Delete a custom Operator (built-in `root` cannot be deleted).
    Delete {
        /// Owning node id.
        node: String,
        /// Operator id or name.
        op: String,
        /// Also remove the Operator's home directory (`?purge_home=true`).
        #[arg(long)]
        purge_home: bool,
    },
    /// Inspect live node UID/ACL/eBPF attachment health and recent audit events.
    Status {
        /// Owning node id.
        node: String,
        /// Operator id or name.
        op: String,
    },
}

/// Pure mapping subcommand → `RequestPlan`. No network I/O.
pub fn plan(sub: &OperatorsCmd) -> Result<RequestPlan> {
    Ok(match sub {
        OperatorsCmd::List { node: None } => RequestPlan::get("/api/operators"),
        OperatorsCmd::List { node: Some(node) } => {
            RequestPlan::get(format!("/api/nodes/{}/operators", urlencode(node)))
        }
        OperatorsCmd::Get { node, op } => RequestPlan::get(format!(
            "/api/nodes/{}/operators/{}",
            urlencode(node),
            urlencode(op)
        )),
        OperatorsCmd::Create { node, json } => {
            RequestPlan::post(format!("/api/nodes/{}/operators", urlencode(node)))
                .with_body(parse_body(Some(json))?.expect("required body"))
        }
        OperatorsCmd::Patch { node, op, json } => RequestPlan::patch(format!(
            "/api/nodes/{}/operators/{}",
            urlencode(node),
            urlencode(op)
        ))
        .with_body(parse_body(Some(json))?.expect("required body")),
        OperatorsCmd::Delete {
            node,
            op,
            purge_home,
        } => {
            let req = RequestPlan::delete(format!(
                "/api/nodes/{}/operators/{}",
                urlencode(node),
                urlencode(op)
            ));
            if *purge_home {
                req.with("purge_home", "true")
            } else {
                req
            }
        }
        OperatorsCmd::Status { node, op } => RequestPlan::get(format!(
            "/api/nodes/{}/operators/{}/status",
            urlencode(node),
            urlencode(op)
        )),
    })
}

/// Execute an `operators` subcommand against the control plane.
pub async fn run(ctx: &Ctx, sub: OperatorsCmd) -> Result<i32> {
    exec_plan(ctx, plan(&sub)?).await
}

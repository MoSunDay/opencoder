//! Parse-level + plan-level coverage for the `operators` command domain and
//! `--operator` injection on `session create` / `exec create`.

use clap::{CommandFactory, FromArgMatches};
use opencoder_cli::cmd::executions::{plan as exec_plan, ExecCmd};
use opencoder_cli::cmd::operators::{plan as op_plan, OperatorsCmd};
use opencoder_cli::cmd::sessions::{plan as session_plan, SessionCmd};
use opencoder_cli::http::RequestPlan;
use opencoder_cli::Cli;
use serde_json::json;

fn try_matches_of(args: &[&str]) -> Result<clap::ArgMatches, clap::Error> {
    let argv: Vec<String> = std::iter::once("opencoder-cli")
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect();
    Cli::command().try_get_matches_from(argv)
}

fn parse_ops(args: &[&str]) -> OperatorsCmd {
    let m = try_matches_of(args).expect("valid operators cli invocation");
    OperatorsCmd::from_arg_matches(m.subcommand_matches("operators").expect("operators sub"))
        .expect("map to OperatorsCmd")
}

fn parse_session(args: &[&str]) -> SessionCmd {
    let m = try_matches_of(args).expect("valid session cli invocation");
    SessionCmd::from_arg_matches(m.subcommand_matches("session").expect("session sub"))
        .expect("map to SessionCmd")
}

fn parse_exec(args: &[&str]) -> ExecCmd {
    let m = try_matches_of(args).expect("valid exec cli invocation");
    ExecCmd::from_arg_matches(m.subcommand_matches("exec").expect("exec sub"))
        .expect("map to ExecCmd")
}

fn check(
    plan: RequestPlan,
    method: reqwest::Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<serde_json::Value>,
) {
    assert_eq!(plan.method, method, "method for {path}");
    assert_eq!(plan.path, path, "path");
    let want: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    assert_eq!(plan.query, want, "query for {path}");
    assert_eq!(plan.body, body, "body for {path}");
}

#[test]
fn operators_list_and_get_and_status_routes() {
    check(
        op_plan(&parse_ops(&["operators", "list"])).unwrap(),
        reqwest::Method::GET,
        "/api/operators",
        &[],
        None,
    );
    check(
        op_plan(&parse_ops(&["operators", "list", "--node", "node04"])).unwrap(),
        reqwest::Method::GET,
        "/api/nodes/node04/operators",
        &[],
        None,
    );
    check(
        op_plan(&parse_ops(&["operators", "get", "node04", "op-alice"])).unwrap(),
        reqwest::Method::GET,
        "/api/nodes/node04/operators/op-alice",
        &[],
        None,
    );
    check(
        op_plan(&parse_ops(&["operators", "status", "node04", "root"])).unwrap(),
        reqwest::Method::GET,
        "/api/nodes/node04/operators/root/status",
        &[],
        None,
    );
}

#[test]
fn operators_create_patch_and_delete_routes() {
    let dir = tempfile::tempdir().unwrap();
    let spec_file = dir.path().join("spec.json");
    let spec = json!({
        "name": "alice",
        "path_grants": [{"path": "/data/shared", "mode": "ro"}],
        "egress_policy": {"mode": "deny_all"}
    });
    std::fs::write(&spec_file, serde_json::to_string(&spec).unwrap()).unwrap();
    let spec_arg = format!("@{}", spec_file.display());

    check(
        op_plan(&parse_ops(&[
            "operators",
            "create",
            "node04",
            "--json",
            &spec_arg,
        ]))
        .unwrap(),
        reqwest::Method::POST,
        "/api/nodes/node04/operators",
        &[],
        Some(spec),
    );

    let patch = json!({"enabled": false, "egress_policy": {"mode": "deny_all"}});
    check(
        op_plan(&parse_ops(&[
            "operators",
            "patch",
            "node04",
            "op-alice",
            "--json",
            r#"{"enabled":false,"egress_policy":{"mode":"deny_all"}}"#,
        ]))
        .unwrap(),
        reqwest::Method::PATCH,
        "/api/nodes/node04/operators/op-alice",
        &[],
        Some(patch),
    );

    check(
        op_plan(&parse_ops(&["operators", "delete", "node04", "op-alice"])).unwrap(),
        reqwest::Method::DELETE,
        "/api/nodes/node04/operators/op-alice",
        &[],
        None,
    );
    check(
        op_plan(&parse_ops(&[
            "operators",
            "delete",
            "node04",
            "op-alice",
            "--purge-home",
        ]))
        .unwrap(),
        reqwest::Method::DELETE,
        "/api/nodes/node04/operators/op-alice",
        &[("purge_home", "true")],
        None,
    );
}

#[test]
fn operators_urlencodes_segments_and_enforces_required_flags() {
    let planned = op_plan(&parse_ops(&["operators", "get", "node/1", "op a"])).unwrap();
    assert_eq!(planned.path, "/api/nodes/node%2F1/operators/op%20a");

    assert!(try_matches_of(&["operators", "create", "node04"]).is_err());
    assert!(try_matches_of(&["operators", "patch", "node04", "op-alice"]).is_err());
    assert!(op_plan(&parse_ops(&[
        "operators",
        "create",
        "node04",
        "--json",
        "{bad"
    ]))
    .is_err());
    assert!(op_plan(&parse_ops(&[
        "operators",
        "patch",
        "node04",
        "op-1",
        "--json",
        "nope"
    ]))
    .is_err());
}

#[test]
fn session_create_injects_top_level_operator_id() {
    let mapped = session_plan(&parse_session(&[
        "session",
        "create",
        "--json",
        r#"{"agent":"act","node_id":"node04"}"#,
        "--operator",
        "op-alice",
    ]))
    .unwrap();
    check(
        mapped,
        reqwest::Method::POST,
        "/api/sessions",
        &[],
        Some(json!({
            "agent": "act",
            "node_id": "node04",
            "operator_id": "op-alice"
        })),
    );

    // Rejects blank --operator or non-object JSON when --operator is supplied.
    assert!(session_plan(&parse_session(&[
        "session",
        "create",
        "--json",
        r#"{"agent":"act"}"#,
        "--operator",
        "   ",
    ]))
    .is_err());
    assert!(session_plan(&parse_session(&[
        "session",
        "create",
        "--json",
        "[1,2]",
        "--operator",
        "op-alice",
    ]))
    .is_err());
}

#[test]
fn exec_create_injects_input_operator_id() {
    // Merges into existing input object.
    let with_input = exec_plan(&parse_exec(&[
        "exec",
        "create",
        "--json",
        r#"{"id":"operator-1","kind":"operator","node_id":"node04","input":{"prompt":"hi"}}"#,
        "--operator",
        "op-alice",
    ]))
    .unwrap();
    check(
        with_input,
        reqwest::Method::POST,
        "/api/executions",
        &[],
        Some(json!({
            "id": "operator-1",
            "kind": "operator",
            "node_id": "node04",
            "input": {"prompt": "hi", "operator_id": "op-alice"}
        })),
    );

    // Creates input object when omitted or null.
    let no_input = exec_plan(&parse_exec(&[
        "exec",
        "create",
        "--json",
        r#"{"id":"operator-2","kind":"operator","node_id":"node04"}"#,
        "--operator",
        "op-root-node04",
    ]))
    .unwrap();
    assert_eq!(
        no_input.body,
        Some(json!({
            "id": "operator-2",
            "kind": "operator",
            "node_id": "node04",
            "input": {"operator_id": "op-root-node04"}
        }))
    );

    // Rejects non-object input or blank --operator.
    assert!(exec_plan(&parse_exec(&[
        "exec",
        "create",
        "--json",
        r#"{"id":"operator-3","kind":"operator","input":"bad"}"#,
        "--operator",
        "op-alice",
    ]))
    .is_err());
    assert!(exec_plan(&parse_exec(&[
        "exec",
        "create",
        "--json",
        r#"{"id":"operator-3","kind":"operator"}"#,
        "--operator",
        "",
    ]))
    .is_err());
}

#[test]
fn help_lists_operators_subcommands_and_operator_flags() {
    let mut root = Cli::command();
    let root_help = root.render_help().to_string();
    assert!(
        root_help.contains("operators"),
        "root help missing operators:
{root_help}"
    );

    let ops_help = root
        .find_subcommand_mut("operators")
        .expect("operators subcommand")
        .render_help()
        .to_string();
    for sub in ["list", "get", "create", "patch", "delete", "status"] {
        assert!(
            ops_help.contains(sub),
            "operators help missing {sub}:
{ops_help}"
        );
    }

    let session_create_help = root
        .find_subcommand_mut("session")
        .unwrap()
        .find_subcommand_mut("create")
        .unwrap()
        .render_help()
        .to_string();
    assert!(
        session_create_help.contains("--operator"),
        "session create help missing --operator:
{session_create_help}"
    );

    let exec_create_help = root
        .find_subcommand_mut("exec")
        .unwrap()
        .find_subcommand_mut("create")
        .unwrap()
        .render_help()
        .to_string();
    assert!(
        exec_create_help.contains("--operator"),
        "exec create help missing --operator:
{exec_create_help}"
    );
}

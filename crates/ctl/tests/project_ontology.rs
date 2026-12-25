#[allow(dead_code)]
#[path = "server_local_defs.rs"]
mod server_local_defs;

use clap::Parser;
use opencoder_cli::cmd::project::{self, ProjectCmd};
use serde_json::json;
use server_local_defs::{api_get, assert_ok, cli, Server, TOKEN};

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: ProjectCmd,
}

#[test]
fn project_ontology_cli_commands_parse_and_map_routes() {
    let args = Args::try_parse_from([
        "ctl",
        "goals",
        "ontology-changes",
        "pg/1",
        "--include-archived",
        "--no-adjacent",
    ])
    .unwrap();
    let plan = project::plan(&args.command).unwrap();
    assert_eq!(plan.method, reqwest::Method::GET);
    assert_eq!(plan.path, "/api/project/goals/pg%2F1/ontology-changes");
    assert_eq!(
        plan.query,
        vec![
            ("include_archived".into(), "true".into()),
            ("include_adjacent".into(), "false".into())
        ]
    );

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("record.json");
    let body = json!({
        "items": [{"target_kind":"entity","target_id":"11111111-1111-4111-8111-111111111111","action":"update","note":"from file"}]
    });
    std::fs::write(&file, body.to_string()).unwrap();
    let args = Args::try_parse_from([
        "ctl",
        "initiatives",
        "ontology-record",
        "pi-1",
        "--json",
        &format!("@{}", file.display()),
    ])
    .unwrap();
    let plan = project::plan(&args.command).unwrap();
    assert_eq!(plan.method, reqwest::Method::POST);
    assert_eq!(plan.path, "/api/project/initiatives/pi-1/ontology-changes");
    assert_eq!(plan.body.unwrap(), body);

    let args = Args::try_parse_from(["ctl", "goals", "ontology-remove", "pg-1", "poc-1"]).unwrap();
    let plan = project::plan(&args.command).unwrap();
    assert_eq!(plan.method, reqwest::Method::DELETE);
    assert_eq!(plan.path, "/api/project/goals/pg-1/ontology-changes/poc-1");

    let args = Args::try_parse_from([
        "ctl",
        "ontology-conflicts",
        "list",
        "--goal",
        "pg-1",
        "--env",
        "debug",
        "--include-archived",
        "--no-adjacent",
    ])
    .unwrap();
    let plan = project::plan(&args.command).unwrap();
    assert_eq!(plan.method, reqwest::Method::GET);
    assert_eq!(plan.path, "/api/project/ontology-conflicts");
    assert_eq!(
        plan.query,
        vec![
            ("goal_id".into(), "pg-1".into()),
            ("env_key".into(), "debug".into()),
            ("include_archived".into(), "true".into()),
            ("include_adjacent".into(), "false".into())
        ]
    );

    let args = Args::try_parse_from([
        "ctl",
        "ontology-conflicts",
        "check",
        "--json",
        r#"{"items":[{"target_kind":"entity","target_id":"11111111-1111-4111-8111-111111111111","action":"update"}]}"#,
    ])
    .unwrap();
    let plan = project::plan(&args.command).unwrap();
    assert_eq!(plan.method, reqwest::Method::POST);
    assert_eq!(plan.path, "/api/project/ontology-conflicts/check");
}

#[tokio::test]
async fn project_ontology_cli_roundtrip_against_real_server() {
    let s = Box::pin(Server::new(None)).await;

    // Create Ontology entity type & entity via CLI.
    assert_ok(
        &s,
        &[
            "ontology",
            "entity-types",
            "create",
            "--json",
            r#"{"key":"module","name":"模块"}"#,
        ],
    )
    .await;
    let kinds = api_get(&s, "/api/ontology/envs/debug/entity-types").await;
    let kind_id = kinds["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["type_key"] == "module")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let entity_body = json!({
        "request_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        "entity_type_id": kind_id,
        "name": "Core Service",
        "source": "# src",
        "ext": "# ext",
        "attributes": {}
    })
    .to_string();
    assert_ok(
        &s,
        &["ontology", "entities", "create", "--json", &entity_body],
    )
    .await;
    let entities = api_get(&s, "/api/ontology/envs/debug/entities").await;
    let entity_id = entities["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "Core Service")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Create two projects via CLI.
    assert_ok(
        &s,
        &[
            "project",
            "goals",
            "create",
            "--json",
            r#"{"title":"Goal A"}"#,
        ],
    )
    .await;
    assert_ok(
        &s,
        &[
            "project",
            "goals",
            "create",
            "--json",
            r#"{"title":"Goal B"}"#,
        ],
    )
    .await;
    let goals = api_get(&s, "/api/project/goals").await;
    let g1 = goals["goals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["title"] == "Goal A")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let g2 = goals["goals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["title"] == "Goal B")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Record change on g1, preflight check for g2, record on g2, verify conflicts, then remove.
    let rec_body =
        json!({"target_kind":"entity","target_id":entity_id,"action":"update","note":"refactor"})
            .to_string();
    assert_ok(
        &s,
        &[
            "project",
            "goals",
            "ontology-record",
            &g1,
            "--json",
            &rec_body,
        ],
    )
    .await;
    let g1_changes = api_get(&s, &format!("/api/project/goals/{g1}/ontology-changes")).await;
    assert_eq!(g1_changes["recorded"], true);
    let change_id = g1_changes["entities"][0]["change"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let preflight_body = json!({
        "exclude_scope_type": "project",
        "exclude_scope_id": g2,
        "items": [{"target_kind":"entity","target_id":entity_id,"action":"delete"}]
    })
    .to_string();
    assert_ok(
        &s,
        &[
            "project",
            "ontology-conflicts",
            "check",
            "--json",
            &preflight_body,
        ],
    )
    .await;

    assert_ok(
        &s,
        &[
            "project",
            "goals",
            "ontology-record",
            &g2,
            "--json",
            &rec_body,
        ],
    )
    .await;
    assert_ok(
        &s,
        &["project", "ontology-conflicts", "list", "--goal", &g1],
    )
    .await;
    let conflicts = api_get(&s, &format!("/api/project/ontology-conflicts?goal_id={g1}")).await;
    assert_eq!(conflicts["summary"]["high_conflicts"], 1);

    assert_ok(
        &s,
        &["project", "goals", "ontology-remove", &g1, &change_id],
    )
    .await;
    assert_ok(&s, &["project", "goals", "ontology-changes", &g1]).await;
    let g1_after = api_get(&s, &format!("/api/project/goals/{g1}/ontology-changes")).await;
    assert_eq!(g1_after["recorded"], false);

    // Non-existent change removal returns CLI exit code 4 (server rejected 404).
    assert_eq!(
        cli(
            &s,
            TOKEN,
            &["project", "goals", "ontology-remove", &g1, "poc-missing"]
        )
        .await,
        4
    );

    // After removing all changes from g1, marking g1 skipped succeeds and exposes skipped=true.
    assert_ok(
        &s,
        &[
            "project",
            "goals",
            "ontology-skip",
            &g1,
            "--note",
            "non-ontology",
        ],
    )
    .await;
    let g1_skipped = api_get(&s, &format!("/api/project/goals/{g1}/ontology-changes")).await;
    assert_eq!(g1_skipped["skipped"], true);
    assert_eq!(g1_skipped["skip_note"], "non-ontology");

    // Undo clears skipped status cleanly.
    assert_ok(&s, &["project", "goals", "ontology-skip", &g1, "--undo"]).await;
    let g1_unskipped = api_get(&s, &format!("/api/project/goals/{g1}/ontology-changes")).await;
    assert_eq!(g1_unskipped["skipped"], false);

    // Skipping g2 (which still has recorded changes) fails with CLI exit code 4 (409 conflict).
    assert_eq!(
        cli(&s, TOKEN, &["project", "goals", "ontology-skip", &g2]).await,
        4
    );
}

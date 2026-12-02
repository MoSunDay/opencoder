//! A bare agent switch (`/plan`, `/act`) must not wait on MCP: it
//! short-circuits before the tool registry is built, so the MCP pool sync —
//! which connects every enabled server with its own init timeout — never
//! runs on the switch path. A compound input (`/plan review the code`) still
//! builds the registry and therefore still waits for the servers to answer,
//! because its tail runs as a real LLM turn with those tools.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use opencoder_core::{resolve_agent, Config, McpServerConfig};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_session::{run, SessionEvent, SessionState};
use opencoder_store::{SessionMeta, Store, TursoStore};

/// An enabled stdio server that accepts the spawn and then stays silent for
/// 30s (far past the init handshake): connecting to it cannot complete while
/// the test is watching. `sh` keeps the fixture portable on Unix.
fn sleeping_server_config() -> McpServerConfig {
    McpServerConfig {
        enabled: true,
        command: Some("sh".into()),
        args: vec!["-c".into(), "sleep 30".into()],
        ..Default::default()
    }
}

fn config_with_sleeping_server() -> Config {
    Config {
        model: "m/g".into(),
        mcp_servers: HashMap::from([("slow".into(), sleeping_server_config())]),
        ..Config::default()
    }
}

async fn mk_session(id: &str, agent: &str, config: Config) -> (tempfile::TempDir, SessionState) {
    let store = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: id.into(),
            agent: Some(agent.into()),
            model: Some("m/g".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let session = SessionState::new(
        id,
        resolve_agent(agent).unwrap(),
        config,
        Arc::new(MockChatClient::new()) as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store)
    .mark_session_created();
    (dir, session)
}

/// A bare `/plan` with an enabled-but-sleeping MCP server must still apply
/// the switch promptly: no registry build, no pool sync, no handshake wait.
async fn bare_plan_switch_does_not_wait_for_mcp_connect() {
    let (_dir, mut session) =
        mk_session("mcp-skip-bare", "act", config_with_sleeping_server()).await;

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev_clone = Arc::clone(&events);
    let started = Instant::now();
    let fut = run(&mut session, "/plan".into(), move |ev| {
        ev_clone.lock().unwrap().push(ev)
    });
    let budget = Duration::from_secs(5);
    tokio::time::timeout(budget, fut)
        .await
        .expect("bare /plan must not wait on the (sleeping) MCP server")
        .unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed < budget,
        "bare /plan applied in {elapsed:?} — the MCP connect must be off this path"
    );

    {
        let evs = events.lock().unwrap();
        assert_eq!(session.agent.name, "plan", "agent switched to plan");
        assert!(
            evs.iter()
                .any(|e| matches!(e, SessionEvent::AgentSwitch(a) if a == "plan")),
            "AgentSwitch(plan) emitted"
        );
        assert!(evs.iter().any(|e| matches!(e, SessionEvent::Done)));
    }
}

/// A compound `/plan <rest>` still builds the registry before applying the
/// switch, so it waits for the MCP handshake: the switch is NOT applied
/// while the sleeping server holds the connect open.
async fn compound_plan_switch_still_waits_for_tools() {
    let (_dir, mut session) =
        mk_session("mcp-wait-compound", "act", config_with_sleeping_server()).await;

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev_clone = Arc::clone(&events);
    let fut = run(&mut session, "/plan review the code".into(), move |ev| {
        ev_clone.lock().unwrap().push(ev)
    });
    let applied = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            // The compound switch must not land while the connect is open.
            let landed = {
                let evs = events.lock().unwrap();
                evs.iter()
                    .any(|e| matches!(e, SessionEvent::AgentSwitch(_)))
            };
            if landed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let waited = applied.is_err();
    // Release the run's borrow of the session before asserting on it.
    drop(fut);
    assert!(
        waited,
        "compound /plan must wait for tool readiness (AgentSwitch arrived early)"
    );
    assert_eq!(
        session.agent.name, "act",
        "no switch applied while the MCP connect is open"
    );
}

/// The two scenarios share process-global state (`mcp::pool::MCP_POOL`, the
/// agent catalog override) and observe wall-clock behaviour: run them
/// SEQUENTIALLY on one runtime. Under the default parallel test harness the
/// compound scenario's in-flight pool handshake perturbs the bare scenario's
/// timing (both racing into `run()`), flipping the bare budget assertion —
/// a scheduling artifact, not a product regression; each scenario's own
/// assertions are unchanged.
#[tokio::test]
async fn bare_switch_and_compound_wait_run_sequentially() {
    bare_plan_switch_does_not_wait_for_mcp_connect().await;
    compound_plan_switch_still_waits_for_tools().await;
}

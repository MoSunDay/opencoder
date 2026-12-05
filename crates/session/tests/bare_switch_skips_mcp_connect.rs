//! A bare agent switch (`/plan`, `/act`) or a bare `/agent` list must not wait
//! on MCP: both short-circuit before the tool registry is built, so the MCP
//! pool sync — which connects every enabled server with its own init timeout —
//! never runs on those paths. A compound input (`/plan review the code`) still
//! builds the registry and therefore still waits for the servers to answer,
//! because its tail runs as a real LLM turn with those tools.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use opencoder_core::{Config, McpServerConfig, resolve_agent};
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_session::{SessionEvent, SessionState, run};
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

/// Drive `run` to completion under `budget` and return the elapsed time.
/// Panics (with the run's result) when the budget expires — that is the
/// signal that an MCP connect gated the command.
async fn run_within_budget(
    session: &mut SessionState,
    input: &str,
    events: &Arc<std::sync::Mutex<Vec<SessionEvent>>>,
    budget: Duration,
) -> Duration {
    let started = Instant::now();
    let ev_clone = Arc::clone(events);
    let fut = run(session, input.to_string(), move |ev| {
        ev_clone.lock().unwrap().push(ev)
    });
    tokio::time::timeout(budget, fut)
        .await
        .unwrap_or_else(|_| panic!("`{input}` must not wait on the (sleeping) MCP server"))
        .unwrap();
    started.elapsed()
}

/// A bare `/plan` with an enabled-but-sleeping MCP server must still apply
/// the switch promptly: no registry build, no pool sync, no handshake wait.
async fn bare_plan_switch_does_not_wait_for_mcp_connect() {
    let (_dir, mut session) =
        mk_session("mcp-skip-bare", "act", config_with_sleeping_server()).await;

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let budget = Duration::from_secs(5);
    let elapsed = run_within_budget(&mut session, "/plan", &events, budget).await;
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

/// A bare `/agent` (agent list) is just as tool-free: it must emit the
/// listing and terminate without paying the registry build / MCP connect.
async fn bare_agent_list_does_not_wait_for_mcp_connect() {
    let (_dir, mut session) =
        mk_session("mcp-skip-agent-list", "act", config_with_sleeping_server()).await;

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let budget = Duration::from_secs(5);
    let elapsed = run_within_budget(&mut session, "/agent", &events, budget).await;
    assert!(
        elapsed < budget,
        "bare /agent listed in {elapsed:?} — the MCP connect must be off this path"
    );

    let evs = events.lock().unwrap();
    assert_eq!(session.agent.name, "act", "a bare /agent switches nothing");
    assert!(
        evs.iter().any(|e| matches!(e, SessionEvent::Status(_))),
        "agent listing emitted, got {evs:?}"
    );
    assert!(evs.iter().any(|e| matches!(e, SessionEvent::Done)));
}

/// A compound `/plan <rest>` still builds the registry before applying the
/// switch, so it waits for the MCP handshake: the switch is NOT applied
/// while the sleeping server holds the connect open. The future is really
/// polled here — the budget expiring is the assertion — so a path that
/// skipped the connect would finish early and fail the test.
async fn compound_plan_switch_still_waits_for_tools() {
    let (_dir, mut session) =
        mk_session("mcp-wait-compound", "act", config_with_sleeping_server()).await;

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev_clone = Arc::clone(&events);
    let fut = run(&mut session, "/plan review the code".into(), move |ev| {
        ev_clone.lock().unwrap().push(ev)
    });
    let outcome = tokio::time::timeout(Duration::from_secs(3), fut).await;
    assert!(
        outcome.is_err(),
        "compound /plan must wait for tool readiness, but the run finished early: {outcome:?}"
    );
    // The timed-out future (and with it the session borrow) is already
    // dropped; the abandoned connect is torn down together with its client.
    {
        let evs = events.lock().unwrap();
        assert_eq!(
            session.agent.name, "act",
            "no switch applied while the MCP connect is open"
        );
        assert!(
            !evs.iter()
                .any(|e| matches!(e, SessionEvent::AgentSwitch(_))),
            "no AgentSwitch may land while the connect is open"
        );
    }
}

/// The three scenarios share process-global state (`mcp::pool::MCP_POOL`, the
/// agent catalog override) and observe wall-clock behaviour: run them
/// SEQUENTIALLY on one runtime. Under the default parallel test harness the
/// compound scenario's in-flight pool handshake perturbs the bare scenarios'
/// timing (all racing into `run()`), flipping their budget assertions —
/// a scheduling artifact, not a product regression; each scenario's own
/// assertions are unchanged.
#[tokio::test]
async fn bare_switch_and_compound_wait_run_sequentially() {
    bare_plan_switch_does_not_wait_for_mcp_connect().await;
    bare_agent_list_does_not_wait_for_mcp_connect().await;
    compound_plan_switch_still_waits_for_tools().await;
}

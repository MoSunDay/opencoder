use std::sync::Arc;

use opencoder_core::{resolve_agent, Config, ConfigMode};
use opencoder_store::{SessionMeta, Store, TursoStore};

use super::*;
use crate::SessionState;

fn session() -> SessionState {
    let dir = tempfile::tempdir().unwrap();
    SessionState::new(
        "model-switch-queue",
        resolve_agent("act").unwrap(),
        Config {
            model: "provider/before".into(),
            ..Config::default()
        },
        Arc::new(opencoder_llm::MockChatClient::new()),
        dir.path().to_path_buf(),
    )
}

#[test]
fn queue_keeps_submission_order_and_drains_once() {
    let queue = ModelSwitchQueue::default();
    assert_eq!(pending_model_switches(&queue), 0);
    queue_model_switch(&queue, ConfigMode::Act, "provider/one");
    queue_config_reload(
        &queue,
        Config {
            model: "provider/reloaded".into(),
            ..Config::default()
        },
        Arc::new(opencoder_llm::MockChatClient::new()),
    );
    queue_model_switch(&queue, ConfigMode::Plan, "provider/two");
    let shared = queue.clone();
    queue_model_switch(&shared, ConfigMode::Act, "provider/three");
    assert_eq!(pending_model_switches(&queue), 4);
    let drained = drain_round_boundaries(&queue);
    assert_eq!(
        drained
            .iter()
            .map(|boundary| boundary.model_pick())
            .collect::<Vec<_>>(),
        vec![
            Some((ConfigMode::Act, "provider/one".to_string())),
            None,
            Some((ConfigMode::Plan, "provider/two".to_string())),
            Some((ConfigMode::Act, "provider/three".to_string())),
        ],
        "picks and reloads keep their relative submission order"
    );
    assert_eq!(
        drained
            .iter()
            .filter(|boundary| boundary.is_config_reload())
            .count(),
        1
    );
    assert!(drain_round_boundaries(&queue).is_empty());
    assert_eq!(pending_model_switches(&queue), 0);
}

/// A store-backed session with its row already created, so `set_shared_model`
/// takes the update path a running session uses.
async fn stored_session(id: &str, model: &str) -> (SessionState, Arc<TursoStore>) {
    let store = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: id.into(),
            agent: Some("act".into()),
            model: Some(model.into()),
            created_at: 1,
            updated_at: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let state = SessionState::new(
        id,
        resolve_agent("act").unwrap(),
        Config {
            model: model.into(),
            ..Config::default()
        },
        Arc::new(opencoder_llm::MockChatClient::new()),
        dir.path().to_path_buf(),
    )
    .with_store(store.clone() as Arc<dyn Store>);
    (state, store)
}

async fn stored_model(store: &Arc<TursoStore>, id: &str) -> Option<String> {
    store
        .get_session(id)
        .await
        .unwrap()
        .and_then(|meta| meta.model)
}

async fn reject_updates(store: &TursoStore, column: &str, message: &str) {
    store
        .conn()
        .await
        .unwrap()
        .execute(
            format!(
                "CREATE TRIGGER reject_mid_turn BEFORE UPDATE OF {column} ON sessions BEGIN SELECT RAISE(FAIL, '{message}'); END"
            ),
            (),
        )
        .await
        .unwrap();
}

/// A queued config reload lands after the current request: the runtime swaps
/// to the new config (model + generation parameters) and client, the Shared
/// base is persisted like the worker's turn-boundary reload, and the display
/// learns the model change first.
#[tokio::test]
async fn config_reload_applies_the_new_config_and_persists_the_shared_base() {
    let (mut session, store) = stored_session("model-switch-reload", "provider/before").await;
    let queue = session.model_switch_queue.clone();
    let client = Arc::new(opencoder_llm::MockChatClient::new());
    let client_ptr = Arc::as_ptr(&client);
    queue_config_reload(
        &queue,
        Config {
            model: "provider/after".into(),
            max_tokens: Some(8192),
            reasoning_effort: Some("high".into()),
            ..Config::default()
        },
        client,
    );
    let mut events = Vec::new();
    apply_queued_model_switches(&mut session, &mut |event| events.push(event)).await;

    assert_eq!(
        pending_model_switches(&queue),
        0,
        "the runner drained the queue"
    );
    assert_eq!(session.config.model, "provider/after");
    assert_eq!(session.effective_config().max_tokens, Some(8192));
    assert_eq!(
        session.effective_config().reasoning_effort.as_deref(),
        Some("high")
    );
    assert_eq!(session.effective_model(), "provider/after");
    assert!(
        std::ptr::eq(Arc::as_ptr(&session.client), client_ptr),
        "the client built by the frontend replaces the runtime one"
    );
    assert_eq!(
        stored_model(&store, "model-switch-reload").await.as_deref(),
        Some("provider/after"),
        "the durable Shared base follows the reload"
    );
    assert!(matches!(
        events.as_slice(),
        [
            SessionEvent::ModelSwitch(model),
            SessionEvent::ConfigReloadApplied { error: None }
        ] if model == "after"
    ));
}

/// Generation-parameter-only reload: the effective model stays, so no
/// `ModelSwitch` is emitted — the applied notification is the whole report.
#[tokio::test]
async fn config_reload_without_a_model_change_reports_no_model_switch() {
    let (mut session, store) = stored_session("model-switch-reload-params", "provider/same").await;
    let queue = session.model_switch_queue.clone();
    queue_config_reload(
        &queue,
        Config {
            model: "provider/same".into(),
            max_tokens: Some(4096),
            ..Config::default()
        },
        Arc::new(opencoder_llm::MockChatClient::new()),
    );
    let mut events = Vec::new();
    apply_queued_model_switches(&mut session, &mut |event| events.push(event)).await;

    assert_eq!(session.effective_model(), "provider/same");
    assert_eq!(session.effective_config().max_tokens, Some(4096));
    assert!(matches!(
        events.as_slice(),
        [SessionEvent::ConfigReloadApplied { error: None }]
    ));
    assert_eq!(
        stored_model(&store, "model-switch-reload-params")
            .await
            .as_deref(),
        Some("provider/same")
    );
}

/// When the Shared base cannot be persisted the reload is refused whole:
/// runtime config, client and model stay untouched, no `ModelSwitch`, the
/// error rides on the notification and the entry is not retried.
#[tokio::test]
async fn config_reload_store_failure_keeps_the_runtime_and_reports() {
    let (mut session, store) =
        stored_session("model-switch-reload-failure", "provider/before").await;
    let client_before = Arc::as_ptr(&session.client);
    reject_updates(&store, "model", "injected mid-turn reload failure").await;
    let queue = session.model_switch_queue.clone();
    queue_config_reload(
        &queue,
        Config {
            model: "provider/rejected".into(),
            max_tokens: Some(8192),
            ..Config::default()
        },
        Arc::new(opencoder_llm::MockChatClient::new()),
    );
    let mut events = Vec::new();
    apply_queued_model_switches(&mut session, &mut |event| events.push(event)).await;

    assert!(matches!(
        events.as_slice(),
        [SessionEvent::ConfigReloadApplied { error: Some(error) }]
            if error.contains("injected mid-turn reload failure")
    ));
    assert_eq!(session.config.model, "provider/before");
    assert_eq!(
        session.config.max_tokens, None,
        "the new config never landed"
    );
    assert_eq!(session.effective_model(), "provider/before");
    assert!(
        std::ptr::eq(Arc::as_ptr(&session.client), client_before),
        "the runtime client is untouched"
    );
    assert_eq!(
        pending_model_switches(&queue),
        0,
        "a refused reload is not retried"
    );
}

/// Picks and reloads drain in one submission order; a refused pick does not
/// stop the reload queued behind it.
#[tokio::test]
async fn pick_and_reload_apply_in_submission_order() {
    let (mut session, store) = stored_session("model-switch-mixed", "provider/before").await;
    reject_updates(&store, "model_overrides_json", "injected pick failure").await;
    let queue = session.model_switch_queue.clone();
    queue_model_switch(&queue, ConfigMode::Act, "provider/refused");
    queue_config_reload(
        &queue,
        Config {
            model: "provider/after".into(),
            ..Config::default()
        },
        Arc::new(opencoder_llm::MockChatClient::new()),
    );
    let mut events = Vec::new();
    apply_queued_model_switches(&mut session, &mut |event| events.push(event)).await;

    assert!(matches!(
        events.as_slice(),
        [
            SessionEvent::ModelOverrideApplied {
                mode,
                model,
                error: Some(_)
            },
            SessionEvent::ModelSwitch(switched),
            SessionEvent::ConfigReloadApplied { error: None }
        ] if mode == "act" && model == "provider/refused" && switched == "after"
    ));
    assert_eq!(session.effective_model(), "provider/after");
    assert_eq!(session.model_override(ConfigMode::Act), None);
}

#[test]
fn mode_keys_roundtrip() {
    for mode in [ConfigMode::Shared, ConfigMode::Act, ConfigMode::Plan] {
        assert_eq!(mode_from_key(mode_key(mode)), Some(mode));
    }
    assert_eq!(mode_from_key("Act"), None);
}

/// An empty queue is a silent no-op: the runner calls this after every LLM
/// round, so the common case must emit nothing.
#[tokio::test]
async fn no_pending_pick_emits_nothing() {
    let mut session = session();
    let mut events = Vec::new();
    apply_queued_model_switches(&mut session, &mut |event| events.push(event)).await;
    assert!(events.is_empty());
    assert_eq!(session.effective_model(), "provider/before");
}

#[tokio::test]
async fn applied_pick_switches_the_effective_model_and_reports_its_mode() {
    let mut session = session();
    let queue = session.model_switch_queue.clone();
    queue_model_switch(&queue, ConfigMode::Act, "provider/after");
    let mut events = Vec::new();
    apply_queued_model_switches(&mut session, &mut |event| events.push(event)).await;

    assert_eq!(session.effective_model(), "provider/after");
    assert_eq!(
        session.model_override(ConfigMode::Act),
        Some("provider/after")
    );
    assert_eq!(
        pending_model_switches(&queue),
        0,
        "the runner drained the queue"
    );
    assert!(matches!(
        events.as_slice(),
        [
            SessionEvent::ModelSwitch(model),
            SessionEvent::ModelOverrideApplied {
                mode,
                model: applied,
                error: None
            }
        ] if model == "after" && mode == "act" && applied == "provider/after"
    ));
}

/// A pick for a mode the current agent does not use changes only that mode's
/// selection: no `ModelSwitch` (the next request keeps its model), but the
/// applied pick is still reported so the display marks the mode's new model.
#[tokio::test]
async fn pick_for_the_other_mode_reports_without_a_model_switch() {
    let mut session = session();
    let queue = session.model_switch_queue.clone();
    queue_model_switch(&queue, ConfigMode::Plan, "provider/plan-pick");
    let mut events = Vec::new();
    apply_queued_model_switches(&mut session, &mut |event| events.push(event)).await;

    assert_eq!(session.effective_model(), "provider/before");
    assert_eq!(
        session.model_override(ConfigMode::Plan),
        Some("provider/plan-pick")
    );
    assert!(matches!(
        events.as_slice(),
        [SessionEvent::ModelOverrideApplied { mode, model, error: None }]
            if mode == "plan" && model == "provider/plan-pick"
    ));
}

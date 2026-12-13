//! Mid-run `/model` picks (TUI parity over HTTP): while a drain runs, the
//! pick is queued on the handle's stable `ModelSwitchQueue` and the runner
//! applies it at its next round boundary — persisting the mode override and
//! announcing `ModelSwitch` (durable) + `ModelOverrideApplied` (live-only,
//! never persisted). An idle pick still persists session meta itself and
//! discards stale queued picks so an explicit choice is never overridden.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::Json;
use opencoder_core::{Config, ConfigMode};
use opencoder_llm::{ChatRequest, ChatStream, LlmEvent};
use opencoder_session::{pending_model_switches, queue_model_switch};
use opencoder_store::{Delivery, EventKind, SessionMeta, Store, TursoStore};
use tokio::sync::mpsc;

use opencoder_web::handle::SessionHandle;

/// First call parks forever (drain stuck inside the in-flight request, so a
/// pick posted then can only apply at a later boundary); later calls record
/// the request model and complete — proving "the next request uses it".
struct ProbeStream {
    calls: AtomicUsize,
    models: std::sync::Mutex<Vec<String>>,
}

impl ProbeStream {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            models: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn models(&self) -> Vec<String> {
        self.models.lock().unwrap().clone()
    }
}

impl ChatStream for ProbeStream {
    fn chat_stream(&self, req: ChatRequest) -> anyhow::Result<mpsc::Receiver<LlmEvent>> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        self.models.lock().unwrap().push(req.model.clone());
        let (tx, rx) = mpsc::channel::<LlmEvent>(128);
        if n == 0 {
            tokio::spawn(async move {
                std::future::pending::<()>().await;
                drop(tx);
            });
        } else {
            tokio::spawn(async move {
                let _ = tx
                    .send(LlmEvent::Completed {
                        text: "recovered".into(),
                        tool_calls: vec![],
                        usage: None,
                    })
                    .await;
            });
        }
        Ok(rx)
    }
}

async fn state(sid: &str) -> (Arc<opencoder_web::AppState>, Arc<SessionHandle>) {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: sid.into(),
            agent: Some("act".into()),
            model: Some("old/model".into()),
            created_at: 0,
            updated_at: 0,
            ..Default::default()
        })
        .await
        .unwrap();
    let handle = SessionHandle::new();
    let handles = opencoder_web::handle::new_handle_map();
    handles.lock().await.insert(sid.into(), handle.clone());
    (
        Arc::new(opencoder_web::AppState {
            config_home: None,
            client_override: None,
            brain: opencoder_web::api_brain::mock_brain(store.clone()),
            store,
            workdir: tempfile::tempdir().unwrap().keep(),
            handles,
            nodes: Arc::new(opencoder_web::nodes_state::NodeHub::new()),
            controls: Arc::new(opencoder_web::control_state::ControlHub::new()),
            team: opencoder_web::team_state::mock(),
            project: opencoder_web::ProjectService::new(),
        }),
        handle,
    )
}

async fn start_probe_drain(
    state: &Arc<opencoder_web::AppState>,
    sid: &str,
    client: Arc<dyn ChatStream>,
) {
    opencoder_web::handle::admit_and_drain(
        state.handles.clone(),
        state.store.clone(),
        sid,
        "work".into(),
        vec![],
        Delivery::Steer,
        client,
        std::env::temp_dir(),
        Config {
            model: "old/model".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

/// Wait until the handle drains AND the stream saw at least `n` calls.
async fn wait_calls(handle: &SessionHandle, client: &ProbeStream, n: usize) {
    for _ in 0..400 {
        if !handle.draining.load(Ordering::SeqCst) {
            panic!("drain ended before reaching {n} LLM calls");
        }
        if client.calls() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("stream never reached {n} calls");
}

async fn wait_idle(handle: &SessionHandle) {
    for _ in 0..400 {
        if !handle.draining.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("drain never went idle");
}

async fn post_model(
    state: &Arc<opencoder_web::AppState>,
    sid: &str,
    value: &str,
    persist_default: bool,
) -> (axum::http::StatusCode, serde_json::Value) {
    let resp = opencoder_web::api::post_model(
        State(state.clone()),
        Path(sid.to_string()),
        Json(opencoder_web::api::ModelBody {
            value: value.into(),
            persist_default,
        }),
    )
    .await
    .into_response();
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

fn durable_switches(rows: &[opencoder_store::SessionEventRecord]) -> Vec<serde_json::Value> {
    rows.iter()
        .filter(|r| r.kind == EventKind::ModelSwitched)
        .map(|r| r.payload.clone())
        .collect()
}

#[tokio::test]
async fn pick_while_draining_returns_queued_and_applies_before_next_request() {
    let sid = "queued-pick";
    let (state, handle) = state(sid).await;
    let probe = ProbeStream::new();
    start_probe_drain(&state, sid, probe.clone()).await;
    wait_calls(&handle, &probe, 1).await;

    let (status, v) = post_model(&state, sid, "acme/next", false).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["queued"], true);
    assert_eq!(v["model"], "acme/next");

    // Enqueue only: the web side writes no store state here — the runner owns
    // persistence at the boundary.
    assert_eq!(
        pending_model_switches(&handle.model_switch_queue),
        1,
        "pick must sit in the handle queue"
    );
    assert_eq!(
        state
            .store
            .get_session(sid)
            .await
            .unwrap()
            .unwrap()
            .model
            .as_deref(),
        Some("old/model"),
        "session meta must be untouched while queued"
    );

    // Soft turn interrupt: the runner finishes the stuck request at its
    // boundary, applies the pick, and the NEXT request is built with it.
    opencoder_session::fire_turn_cancel(&handle.turn_cancel);
    wait_idle(&handle).await;

    assert_eq!(
        probe.models()[1],
        "acme/next",
        "next request must use the pick"
    );
    let overrides = state
        .store
        .get_session_model_overrides(sid)
        .await
        .unwrap()
        .expect("runner persisted the mode override");
    assert_eq!(overrides.act.as_deref(), Some("acme/next"));
    // An Act pick never rewrites the runtime base: the applied model lives in
    // the Act slot above, and every resume re-derives it from there.
    assert_eq!(handle.overrides.lock().await.model, None);
    let switches = durable_switches(&state.store.events_after(sid, 0).await.unwrap());
    assert!(
        switches.iter().any(|p| p["model"] == "next"),
        "the runner announces the applied pick durably (bare model id): {switches:?}"
    );
}

#[tokio::test]
async fn applied_frame_is_live_only_never_persisted() {
    let sid = "applied-live-only";
    let (state, handle) = state(sid).await;
    let mut rx = handle.tx.subscribe();
    let probe = ProbeStream::new();
    start_probe_drain(&state, sid, probe.clone()).await;
    wait_calls(&handle, &probe, 1).await;

    let (_, v) = post_model(&state, sid, "live/model", false).await;
    assert_eq!(v["queued"], true);
    opencoder_session::fire_turn_cancel(&handle.turn_cancel);
    wait_idle(&handle).await;

    // Live: the applied receipt reached the broadcast…
    let mut saw_applied = false;
    while let Ok(evt) = rx.try_recv() {
        if evt.kind == "model_override_applied" {
            assert_eq!(evt.data["model"], "live/model");
            assert_eq!(evt.data["mode"], "act");
            saw_applied = true;
        }
    }
    assert!(
        saw_applied,
        "ModelOverrideApplied must reach live subscribers"
    );
    // …but no persistence surface may record it (event.rs is_ephemeral_frame).
    let rows = state.store.events_after(sid, 0).await.unwrap();
    let kinds: Vec<&str> = rows.iter().filter_map(|r| r.sse_kind.as_deref()).collect();
    assert!(
        !kinds.contains(&"model_override_applied"),
        "applied receipt must never be persisted; got {kinds:?}"
    );
}

#[tokio::test]
async fn persist_default_while_draining_is_409_side_effect_free() {
    let sid = "persist-idle-only";
    let (state, handle) = state(sid).await;
    let probe = ProbeStream::new();
    start_probe_drain(&state, sid, probe.clone()).await;
    wait_calls(&handle, &probe, 1).await;

    let (status, v) = post_model(&state, sid, "new/model", true).await;
    assert_eq!(status, axum::http::StatusCode::CONFLICT, "{v}");
    assert_eq!(v["error"], "persist_default applies when idle");
    // Side-effect free: no enqueue, no meta write, no override flip, no
    // global config write.
    assert_eq!(pending_model_switches(&handle.model_switch_queue), 0);
    assert_eq!(
        state
            .store
            .get_session(sid)
            .await
            .unwrap()
            .unwrap()
            .model
            .as_deref(),
        Some("old/model")
    );
    assert!(handle.overrides.lock().await.model.is_none());
    let persisted = durable_switches(&state.store.events_after(sid, 0).await.unwrap());
    assert!(
        persisted.is_empty(),
        "no model_switched may be persisted: {persisted:?}"
    );
}

#[tokio::test]
async fn idle_pick_discards_stale_queued_pick() {
    let sid = "idle-discards";
    let (state, handle) = state(sid).await;
    // A pick that raced past the last boundary of an already-ended drain.
    queue_model_switch(&handle.model_switch_queue, ConfigMode::Act, "stale/model");
    assert_eq!(pending_model_switches(&handle.model_switch_queue), 1);

    let (status, v) = post_model(&state, sid, "fresh/model", false).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    assert!(
        v.get("queued").is_none(),
        "an idle pick applies immediately, not queued: {v}"
    );
    // The explicit idle choice wins: the stale entry is dropped, never applied.
    assert_eq!(pending_model_switches(&handle.model_switch_queue), 0);
    assert_eq!(
        handle.overrides.lock().await.model.as_deref(),
        Some("fresh/model")
    );
    assert_eq!(
        state
            .store
            .get_session(sid)
            .await
            .unwrap()
            .unwrap()
            .model
            .as_deref(),
        Some("fresh/model")
    );
    let overrides = state.store.get_session_model_overrides(sid).await.unwrap();
    assert!(
        overrides.as_ref().and_then(|o| o.act.as_deref()) != Some("stale/model"),
        "the discarded pick must never land in the mode overrides: {overrides:?}"
    );
    let switches = durable_switches(&state.store.events_after(sid, 0).await.unwrap());
    assert_eq!(switches.len(), 1, "exactly the idle pick is announced");
    assert_eq!(switches[0]["model"], "fresh/model");
}

#[tokio::test]
async fn pick_queued_after_last_boundary_applies_on_next_drain() {
    let sid = "queued-next-drain";
    let (state, handle) = state(sid).await;
    queue_model_switch(&handle.model_switch_queue, ConfigMode::Act, "late/next");

    let probe = ProbeStream::new();
    start_probe_drain(&state, sid, probe.clone()).await;
    // The new drain's first round boundary applies the surviving pick BEFORE
    // building the request — the very first call already uses it.
    wait_calls(&handle, &probe, 1).await;
    assert_eq!(
        probe.models()[0],
        "late/next",
        "first request must use the queued pick"
    );

    // Let the drain finish; the applied Act pick is announced durably and
    // stays in its own slot — the runtime base is untouched.
    opencoder_session::fire_turn_cancel(&handle.turn_cancel);
    wait_idle(&handle).await;
    assert_eq!(
        handle.overrides.lock().await.model,
        None,
        "an Act pick must not rewrite the shared base"
    );
    let overrides = state
        .store
        .get_session_model_overrides(sid)
        .await
        .unwrap()
        .expect("override row written");
    assert_eq!(overrides.act.as_deref(), Some("late/next"));
    let switches = durable_switches(&state.store.events_after(sid, 0).await.unwrap());
    assert!(
        switches.iter().any(|p| p["model"] == "next"),
        "runner announces bare id: {switches:?}"
    );
}

/// A Plan pick lands in the Plan slot and never fossilizes into the runtime
/// base: `handle.overrides.model` is the Shared base for the NEXT drain, and
/// a mode pick rewrites it only for `shared` (regression: any-mode write-back
/// turned one mode's pick into every mode's base model).
#[tokio::test]
async fn plan_pick_does_not_rewrite_shared_override() {
    let sid = "plan-pick-base";
    let (state, handle) = state(sid).await;
    // Queued before the drain: the first round boundary applies it.
    queue_model_switch(&handle.model_switch_queue, ConfigMode::Plan, "late/plan");

    let probe = ProbeStream::new();
    start_probe_drain(&state, sid, probe.clone()).await;
    wait_calls(&handle, &probe, 1).await;
    // The running agent is act: the Plan slot never touches this request.
    assert_eq!(probe.models()[0], "old/model");
    opencoder_session::fire_turn_cancel(&handle.turn_cancel);
    wait_idle(&handle).await;

    let overrides = state
        .store
        .get_session_model_overrides(sid)
        .await
        .unwrap()
        .expect("runner persisted the mode override");
    assert_eq!(overrides.plan.as_deref(), Some("late/plan"));
    assert_ne!(
        overrides.act.as_deref(),
        Some("late/plan"),
        "the pick must stay in the Plan slot: {overrides:?}"
    );
    assert_eq!(
        handle.overrides.lock().await.model,
        None,
        "a Plan pick must not rewrite the shared base"
    );
}

/// While a drain runs, a queued pick derives its slot from the agent the
/// drain ACTUALLY executes (resume prefers the stored session agent), not
/// from a stale runtime override left by an earlier run (regression: the
/// sticky `overrides.agent` routed an act session's pick into Plan).
#[tokio::test]
async fn running_pick_uses_drain_agent_not_stale_override() {
    let sid = "running-pick-slot";
    let (state, handle) = state(sid).await;
    // Stale runtime override from an earlier run.
    handle.overrides.lock().await.agent = Some("plan".into());

    let probe = ProbeStream::new();
    start_probe_drain(&state, sid, probe.clone()).await;
    wait_calls(&handle, &probe, 1).await;
    let (status, v) = post_model(&state, sid, "acme/running", false).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    opencoder_session::fire_turn_cancel(&handle.turn_cancel);
    wait_idle(&handle).await;

    let overrides = state
        .store
        .get_session_model_overrides(sid)
        .await
        .unwrap()
        .expect("pick applied at the boundary");
    assert_eq!(
        overrides.act.as_deref(),
        Some("acme/running"),
        "the pick must land in the drain's ACTUAL agent slot: {overrides:?}"
    );
    assert_ne!(
        overrides.plan.as_deref(),
        Some("acme/running"),
        "a stale `plan` override must not route the pick into the Plan slot"
    );
    // And the request really ran on it: the act slot applies to the act agent.
    assert_eq!(probe.models()[1], "acme/running");
}

/// Positive half of the Shared-only mirror contract: a SHARED pick MUST
/// rewrite `handle.overrides.model` (TUI worker parity — the next drain's
/// base starts from what the user saw applied), while Act/Plan picks never
/// do. Guards the gate that `plan_pick_does_not_rewrite_shared_override`
/// only asserts from the negative side.
#[tokio::test]
async fn shared_pick_still_mirrors_runtime_override() {
    let sid = "shared-pick-mirror";
    let (state, handle) = state(sid).await;
    queue_model_switch(
        &handle.model_switch_queue,
        ConfigMode::Shared,
        "late/shared",
    );

    let probe = ProbeStream::new();
    start_probe_drain(&state, sid, probe.clone()).await;
    wait_calls(&handle, &probe, 1).await;
    opencoder_session::fire_turn_cancel(&handle.turn_cancel);
    wait_idle(&handle).await;

    let overrides = state
        .store
        .get_session_model_overrides(sid)
        .await
        .unwrap()
        .expect("runner persisted the mode override");
    assert_eq!(overrides.shared.as_deref(), Some("late/shared"));
    assert_eq!(
        handle.overrides.lock().await.model.as_deref(),
        Some("late/shared"),
        "a Shared pick must mirror into the runtime base"
    );
}

/// Spin-up window: `draining` is already true before the drain's `resume`
/// resolved the agent (`active_agent` still None). The queued pick must
/// derive its slot from the session meta agent ("act") — the same source
/// resume prefers — instead of a stale runtime override.
#[tokio::test]
async fn queued_pick_falls_back_to_session_agent_before_resume() {
    let sid = "spin-up-slot";
    let (state, handle) = state(sid).await;
    // Simulate the window: drain flag set, resume not finished yet.
    handle.draining.store(true, Ordering::SeqCst);

    let (status, v) = post_model(&state, sid, "acme/spinup", false).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    assert_eq!(v["queued"], true);
    handle.draining.store(false, Ordering::SeqCst);

    let boundaries = opencoder_session::drain_round_boundaries(&handle.model_switch_queue);
    let picks: Vec<_> = boundaries.iter().filter_map(|b| b.model_pick()).collect();
    assert_eq!(
        picks,
        vec![(ConfigMode::Act, "acme/spinup".to_string())],
        "the spin-up pick must derive its mode from the stored session agent"
    );
}

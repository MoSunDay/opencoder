//! Insurance for the session's terminal-exit contract (pinned by
//! `crates/session/tests/model_switch_cancel_drain.rs`): after
//! `cancel_running_turn`, the runner still reports the changes queued during
//! the cancelled turn — `ConfigReloadApplied` and `ModelOverrideApplied`,
//! both before `Status("interrupted")` / `Done` — followed by the worker's
//! completion for the cancelled generation. The fold must reconcile that
//! sequence exactly like a live turn's receipts: the pending pick entry goes,
//! the display committed at queue time stays, no failure marker appears,
//! nothing is sent to the worker, and the cancelled run ends idle with the
//! stale-completion guard cleared.

use std::collections::HashMap;
use std::sync::Mutex;

use opencoder_core::ConfigMode;
use opencoder_session::ModelSwitchQueue;
use tokio::sync::mpsc::error::TryRecvError;

use super::config_busy_gate_tests::{config, markers};
use super::*;
use crate::model_session_switch::queue_session_switch;
use crate::worker::ChildRuntimeHandles;
use opencoder_store::{SessionMeta, TursoStore};

#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn cancel_receipts_fold_before_done_and_leave_the_display_committed() {
    let _guard = HOME_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let sid = "cancel-receipts-before-done";
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: sid.into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let config = config();
    let mut chat = ChatView {
        agent: "act".into(),
        ..Default::default()
    };
    let queue = ModelSwitchQueue::default();

    // `/model n` while the turn runs: the pick is queued and the display is
    // committed at once, with a bookkeeping entry for the runner's verdict.
    queue_session_switch(
        serde_json::json!({"modes":{"act":{"model":"deepseek/deepseek-chat"}}}),
        &queue,
        &mut chat,
        &config,
    );
    assert_eq!(chat.model, "deepseek/deepseek-chat");
    assert_eq!(chat.pending_model_picks.len(), 1);

    // Esc: the run stops locally — `running` drops at once and `cancelled`
    // arms the stale-completion guard for the worker's later TurnDone.
    let mut child_runtime = ChildRuntimeHandles {
        cancels: Arc::new(Mutex::new(HashMap::new())),
        turn_cancels: Arc::new(Mutex::new(HashMap::new())),
        steer_gates: Arc::new(Mutex::new(HashMap::new())),
        model_switches: queue.clone(),
    };
    let mut cancel = CancellationToken::new();
    let mut turn_gen = 0u64;
    let mut running = true;
    let mut cancelled = false;
    let mut follow = true;
    cancel_running_turn(
        &mut chat,
        &mut cancel,
        &mut turn_gen,
        &mut child_runtime,
        &mut running,
        &mut cancelled,
        &mut follow,
    )
    .await;
    assert!(!running && cancelled, "the cancel is local and immediate");
    assert!(cancel.is_cancelled());

    // The runner applies the queued change before its terminal frames; the
    // worker's completion then arrives tagged with the cancelled generation.
    let frames = vec![
        UiEvent::Session(SessionEvent::ConfigReloadApplied { error: None }),
        UiEvent::Session(SessionEvent::ModelOverrideApplied {
            mode: "act".into(),
            model: "deepseek/deepseek-chat".into(),
            error: None,
        }),
        UiEvent::Session(SessionEvent::LlmRoundEnd),
        UiEvent::Session(SessionEvent::Status("interrupted".into())),
        UiEvent::Session(SessionEvent::Done),
        UiEvent::TurnDone("act".into(), 0),
    ];
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(64);
    let (_evt_tx, mut evt_rx) = mpsc::channel::<UiEvent>(64);
    let mut queue_items: Vec<(i64, String)> = Vec::new();
    let mut plan_skill_active = false;
    let mut admit = crate::queue_admitter::AdmitUiState::default();
    let mut drain_pending = false;
    let mut skip_next_render = false;
    let mut notepad: Option<crate::notepad::NotepadView> = None;
    let mut question_menu: Option<crate::question_menu::QuestionMenu> = None;
    let question_hub = Arc::new(opencoder_session::QuestionHub::new());
    let mut reset = crate::reset_rebuild::ResetRebuildState::default();
    for frame in frames {
        let flow = fold_ui_events(
            Some(frame),
            &mut chat,
            &config,
            &store,
            sid,
            &mut queue_items,
            &mut plan_skill_active,
            &mut admit,
            &mut running,
            &mut cancelled,
            &mut drain_pending,
            &mut skip_next_render,
            &mut follow,
            &cmd_tx,
            &mut cancel,
            &mut turn_gen,
            &mut evt_rx,
            &mut notepad,
            &mut question_menu,
            &question_hub,
            &mut reset,
        )
        .await;
        assert!(
            matches!(flow, LoopFlow::Proceed),
            "the cancel path stays live"
        );
    }

    assert!(!running, "the cancelled run ends idle");
    assert!(!cancelled, "Done cleared the stale-completion guard");
    assert!(!drain_pending);
    assert_eq!(
        chat.pending_model_picks.len(),
        0,
        "the verdict dropped the bookkeeping entry"
    );
    assert_eq!(
        chat.model_overrides
            .as_ref()
            .and_then(|o| o.get(ConfigMode::Act)),
        Some("deepseek/deepseek-chat"),
        "the display committed at queue time stays"
    );
    let failed: Vec<String> = markers(&chat)
        .into_iter()
        .filter(|m| m.contains("failed") || m.contains("refused"))
        .collect();
    assert!(failed.is_empty(), "no failure marker: {failed:?}");
    assert!(
        matches!(cmd_rx.try_recv(), Err(TryRecvError::Empty)),
        "receipts send no worker command"
    );
    assert!(matches!(evt_rx.try_recv(), Err(TryRecvError::Empty)));
}

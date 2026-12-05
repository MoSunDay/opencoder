//! Explicit user actions clear the hard-cancel `interrupt_latched` latch:
//! an Enter submit (this file — both idle-submit paths share the
//! `begin_submitted_turn` launch tail) and the queue-panel `>` submit-now
//! click (`steer_remote_interrupt_tests`). The latch must survive idle
//! boundaries but never outlive the user's next deliberate submission.

use super::*;

use opencoder_store::{SessionMeta, TursoStore};

/// An explicit Enter submit after a hard cancel clears the latch (and the
/// cancel flag) and starts the turn normally — the user is driving again.
#[tokio::test]
async fn explicit_submit_clears_interrupt_latch() {
    let sid = "hard-cancel-submit";
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: sid.into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut chat = ChatView {
        agent: "act".into(),
        interrupt_latched: true,
        ..Default::default()
    };
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(64);
    let (admit_tx, _admit_rx) = mpsc::channel(8);
    let (sidecar_tx, _sidecar_rx) = mpsc::channel(8);
    let mut admit_st = crate::queue_admitter::AdmitUiState::default();
    let mut running = false;
    let mut turn_gen = 0u64;
    let mut queue_items = Vec::new();
    let mut pending_images = Vec::new();
    let mut history = Vec::new();
    let mut hist_idx = None;
    let mut active_skill = None;
    let mut active_skill_body = None;
    let mut sys_tokens = 0u64;
    let skill_handle = std::sync::Arc::new(std::sync::Mutex::new(None));
    let mut plan_skill_active = false;
    let mut clear_confirm = None;
    let mut mode_flash = None;
    let mut plan_edit = None;
    let mut notepad = None;
    let mut task_picker = None;
    let mut model_menu = None;
    let mut mcp_menu = None;
    let mut cli_menu = None;
    let mut skill_toggle_menu = None;
    let mut cache_salt_menu = None;
    let mut config = opencoder_core::Config::default();
    let mut cancel = CancellationToken::new();
    let mut task_elapsed_ms = 0u64;
    let mut cancelled = true;
    let mut follow = false;
    let mut body_refresh_pending = false;
    let mut agent_menu = None;
    let mut subtask_ui = crate::subtask_events::SubtaskUi::new();
    let client: std::sync::Arc<dyn opencoder_llm::ChatStream> =
        std::sync::Arc::new(opencoder_llm::MockChatClient::new());
    let mut subtask_view = None;
    let workdir = tempfile::tempdir().unwrap();
    let agent_name = chat.agent.clone();

    let flow = crate::app::app_submit::handle_submit_action(
        "hello".to_string(),
        &mut running,
        &mut turn_gen,
        &admit_tx,
        &mut admit_st,
        &mut queue_items,
        &mut pending_images,
        sid,
        &mut history,
        &mut hist_idx,
        &mut active_skill,
        &mut active_skill_body,
        &mut sys_tokens,
        &agent_name,
        workdir.path(),
        &skill_handle,
        &mut chat,
        &sidecar_tx,
        &store,
        &mut plan_skill_active,
        &mut clear_confirm,
        &mut mode_flash,
        0,
        &mut plan_edit,
        &mut notepad,
        &mut task_picker,
        &mut model_menu,
        &mut mcp_menu,
        &mut cli_menu,
        &mut skill_toggle_menu,
        &mut cache_salt_menu,
        &mut config,
        &cmd_tx,
        &mut cancel,
        &mut task_elapsed_ms,
        &mut cancelled,
        &mut follow,
        &mut body_refresh_pending,
        &mut agent_menu,
        &mut subtask_ui,
        &client,
        &mut subtask_view,
    )
    .await;

    assert!(matches!(flow, crate::app::app_loop::LoopFlow::Proceed));
    assert!(
        !chat.interrupt_latched,
        "explicit submit lifts the hard-cancel latch"
    );
    assert!(!cancelled, "explicit submit consumes the cancel flag");
    assert!(running, "the submitted turn started");
    assert!(matches!(cmd_rx.try_recv(), Ok(UiCmd::ResetCancel(_, _))));
    match cmd_rx.try_recv() {
        Ok(UiCmd::Prompt(text, _)) => assert_eq!(text, "hello"),
        other => panic!("expected the submitted prompt, got {other:?}"),
    }
}

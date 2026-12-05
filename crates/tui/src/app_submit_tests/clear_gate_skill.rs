//! Idle submit × clear-context gate × `$skill`: a refused or armed
//! `/act_clear_context $skill …` must not activate or persist the skill. The
//! runner resolves and persists the compound tail's skill only when the fold
//! actually fires; a plain `$skill` prompt still activates eagerly.

use std::sync::{Arc, Mutex};

use opencoder_core::Config;
use opencoder_llm::{ChatStream, MockChatClient};
use opencoder_store::{SessionMeta, Store, TursoStore};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::handle_submit_action;
use crate::app::app_loop::LoopFlow;
use crate::chat::ChatView;
use crate::worker::UiCmd;

const SESSION: &str = "sess-clear-gate-skill";
const PROBE_BODY: &str = "probe body";

/// Runs `future` with a private skills root holding one resolvable skill
/// `probe` (task-local execution root; no process-env mutation).
async fn with_probe_skill<F: std::future::Future<Output = ()>>(future: F) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(".opencoder").join("skills");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("probe.md"),
        format!("---\nname: probe\ndescription: probe skill\n---\n{PROBE_BODY}\n"),
    )
    .unwrap();
    opencoder_core::skill::with_execution(Some(root), future).await;
    drop(dir);
}

async fn seeded_store() -> Arc<dyn Store> {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: SESSION.into(),
            agent: Some("plan".into()),
            model: Some("m/g".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    store
}

/// Everything a test inspects after one idle submit.
struct Outcome {
    flow: LoopFlow,
    clear_confirm: Option<crate::clear_confirm::ClearConfirm>,
    mode_flash: Option<(String, u32)>,
    active_skill: Option<String>,
    skill_handle: Option<String>,
    plan_skill_active: bool,
    history: Vec<String>,
    running: bool,
    cancelled: bool,
    cmd_rx: mpsc::Receiver<UiCmd>,
}

async fn submit(text: &str, chat: &mut ChatView, store: &Arc<dyn Store>) -> Outcome {
    let (cmd_tx, cmd_rx) = mpsc::channel(64);
    let (admit_tx, _admit_rx) = mpsc::channel(8);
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
    let skill_handle: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (sidecar_tx, _sidecar_rx) = mpsc::channel(8);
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
    let mut config = Config::default();
    let mut cancel = CancellationToken::new();
    let mut task_elapsed_ms = 0u64;
    let mut cancelled = true;
    let mut follow = true;
    let mut body_refresh_pending = false;
    let mut agent_menu = None;
    let mut subtask_ui = crate::subtask_events::SubtaskUi::new();
    let client: Arc<dyn ChatStream> = Arc::new(MockChatClient::new());
    let mut subtask_view = None;
    let workdir = tempfile::tempdir().unwrap();
    let agent_name = chat.agent.clone();
    let flow = handle_submit_action(
        text.to_string(),
        &mut running,
        &mut turn_gen,
        &admit_tx,
        &mut admit_st,
        &mut queue_items,
        &mut pending_images,
        SESSION,
        &mut history,
        &mut hist_idx,
        &mut active_skill,
        &mut active_skill_body,
        &mut sys_tokens,
        &agent_name,
        workdir.path(),
        &skill_handle,
        chat,
        &sidecar_tx,
        store,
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
    let skill_handle_now = skill_handle.lock().unwrap().clone();
    Outcome {
        flow,
        clear_confirm,
        mode_flash,
        active_skill,
        skill_handle: skill_handle_now,
        plan_skill_active,
        history,
        running,
        cancelled,
        cmd_rx,
    }
}

/// Skill-only `$token` submit (the `clean == empty` path) clears the
/// hard-cancel latch and the cancel flag through the shared
/// `begin_submitted_turn` tail — parity with the plain-prompt submit.
#[tokio::test]
async fn skill_only_submit_clears_interrupt_latch_and_cancelled() {
    with_probe_skill(async {
        let store = seeded_store().await;
        let mut chat = ChatView {
            agent: "act".into(),
            interrupt_latched: true,
            ..Default::default()
        };
        let mut out = submit("$probe", &mut chat, &store).await;
        assert!(matches!(out.flow, LoopFlow::Proceed));
        assert!(
            !chat.interrupt_latched,
            "skill-only submit lifts the hard-cancel latch"
        );
        assert!(!out.cancelled, "skill-only submit consumes the cancel flag");
        assert!(out.running, "the submitted turn started");
        assert_eq!(out.active_skill.as_deref(), Some("probe"));
        assert!(matches!(
            out.cmd_rx.try_recv(),
            Ok(UiCmd::ResetCancel(_, _))
        ));
        match out.cmd_rx.try_recv() {
            // The RAW `$token` goes to the runner (resolved at consumption).
            Ok(UiCmd::Prompt(text, _)) => assert_eq!(text, "$probe"),
            other => panic!("expected the raw skill token prompt, got {other:?}"),
        }
    })
    .await;
}

async fn persisted_skill(store: &Arc<dyn Store>) -> Option<String> {
    store.get_session(SESSION).await.unwrap().unwrap().skill
}

/// Act mode refuses the fold: the skill in the compound tail is neither
/// activated in memory nor written to the row, and nothing is sent.
#[tokio::test]
async fn refused_clear_context_does_not_activate_or_persist_skill() {
    with_probe_skill(async {
        let store = seeded_store().await;
        let mut chat = ChatView {
            agent: "act".into(),
            ..Default::default()
        };
        let mut out = submit(
            "/act_clear_context $probe finish the summary",
            &mut chat,
            &store,
        )
        .await;
        assert!(matches!(out.flow, LoopFlow::Proceed));
        assert!(out.clear_confirm.is_none(), "act mode never arms");
        assert!(
            out.mode_flash.is_some(),
            "the refusal raises the mode flash"
        );
        assert_eq!(out.active_skill, None);
        assert_eq!(out.skill_handle, None, "no in-memory activation");
        assert!(!out.plan_skill_active);
        assert_eq!(persisted_skill(&store).await, None, "no persistence");
        assert!(!out.running);
        assert!(out.cmd_rx.try_recv().is_err(), "nothing is sent");
        assert_eq!(
            out.history,
            vec!["/act_clear_context $probe finish the summary".to_string()],
            "↑ recalls the verbatim text"
        );
    })
    .await;
}

/// Plan mode arms the countdown: the armed rest keeps the raw `$skill` token
/// for the runner to resolve at fire time, the Esc draft is the verbatim
/// text, and the skill is untouched until then.
#[tokio::test]
async fn armed_clear_context_defers_skill_to_fire_time() {
    with_probe_skill(async {
        let store = seeded_store().await;
        let mut chat = ChatView {
            agent: "plan".into(),
            ..Default::default()
        };
        let mut out = submit(
            "/act_clear_context $probe finish the summary",
            &mut chat,
            &store,
        )
        .await;
        assert!(matches!(out.flow, LoopFlow::Proceed));
        let cc = out.clear_confirm.expect("an idle plan session arms");
        assert_eq!(
            cc.rest.as_deref(),
            Some("$probe finish the summary"),
            "the runner resolves the token when the fold fires"
        );
        assert_eq!(
            cc.restore_draft.as_deref(),
            Some("/act_clear_context $probe finish the summary"),
            "Esc restores the verbatim draft"
        );
        assert_eq!(out.active_skill, None);
        assert_eq!(
            out.skill_handle, None,
            "no in-memory activation before the fold runs"
        );
        assert!(!out.plan_skill_active);
        assert_eq!(
            persisted_skill(&store).await,
            None,
            "no persistence before the fold runs"
        );
        assert!(out.cmd_rx.try_recv().is_err(), "arming sends nothing");
        assert!(
            out.history.is_empty(),
            "↑ history is written when the command fires, not when it arms"
        );
    })
    .await;
}

/// Control: a plain `$skill` prompt on the same submit path still activates
/// the skill in memory, persists it and starts the turn with the clean text.
#[tokio::test]
async fn plain_skill_prompt_still_activates_and_persists() {
    with_probe_skill(async {
        let store = seeded_store().await;
        let mut chat = ChatView {
            agent: "plan".into(),
            ..Default::default()
        };
        let mut out = submit("$probe review this", &mut chat, &store).await;
        assert!(matches!(out.flow, LoopFlow::Proceed));
        assert!(out.clear_confirm.is_none());
        assert_eq!(out.active_skill.as_deref(), Some("probe"));
        let body = out.skill_handle.as_deref().expect("activated in memory");
        assert!(body.contains(PROBE_BODY), "body: {body}");
        assert_eq!(
            persisted_skill(&store).await.as_deref(),
            Some(body),
            "the row mirrors the handle"
        );
        assert!(out.running);
        // `start_turn` rebinding the cancel token precedes the prompt itself.
        assert!(matches!(
            out.cmd_rx.try_recv(),
            Ok(UiCmd::ResetCancel(_, 1))
        ));
        match out.cmd_rx.try_recv() {
            Ok(UiCmd::Prompt(text, _)) => assert_eq!(text, "review this"),
            other => panic!("expected the cleaned prompt, got {other:?}"),
        }
    })
    .await;
}

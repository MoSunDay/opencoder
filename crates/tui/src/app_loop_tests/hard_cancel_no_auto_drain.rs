//! Hard-cancel must suppress every automatic queue+steer commit path:
//! after a hard cancel (double-Esc / Ctrl+C arm / the subagent-drain
//! interrupt) the preserved rows wait for an EXPLICIT user submit — never
//! an auto-drain. The `interrupt_latched` view latch plus the loop's
//! `drain_pending`/`cancelled` bookkeeping encode this:
//!
//! * the cancelled turn's `Done` kills any drain arm (gap A),
//! * a stale `TurnDone` arriving after a cancel kills the arm the `Done`
//!   armed before the Esc landed (gap B),
//! * a latched idle `Done` re-syncs the mirrors but NEVER arms the drain
//!   (gap C).
//!
//! The explicit-submit and `>`-click latch clears live in
//! `hard_cancel_explicit_submit.rs` / `steer_remote_interrupt_tests.rs`; the
//! stranded-admit re-kick latch guard in `idle_rekick.rs`.

use super::*;

use opencoder_store::{Delivery, SessionMeta, TursoStore};

/// Fresh in-memory store with session `sid` and one stranded QUEUE row.
async fn seeded_store_with_queue_row(sid: &str) -> Arc<dyn Store> {
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    store
        .create_session(&SessionMeta {
            id: sid.into(),
            ..Default::default()
        })
        .await
        .unwrap();
    store
        .admit_input(&crate::app_helpers::mk_input_with_images(
            sid,
            Delivery::Queue,
            "queued prompt A",
            None,
            &[],
        ))
        .await
        .unwrap();
    store
}

async fn admit_steer_row(store: &Arc<dyn Store>, sid: &str) {
    store
        .admit_input(&crate::app_helpers::mk_input_with_images(
            sid,
            Delivery::Steer,
            "steer prompt A",
            None,
            &[],
        ))
        .await
        .unwrap();
}

fn empty_child_runtime() -> crate::worker::ChildRuntimeHandles {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    crate::worker::ChildRuntimeHandles {
        cancels: Arc::new(Mutex::new(HashMap::new())),
        turn_cancels: Arc::new(Mutex::new(HashMap::new())),
        steer_gates: Arc::new(Mutex::new(HashMap::new())),
        model_switches: Default::default(),
    }
}

/// Fold one `UiEvent` through `fold_ui_events` with fresh throwaway loop
/// locals (render/follow/notepad). Tests inspect their own `&mut` state.
#[allow(clippy::too_many_arguments)]
async fn fold_ev(
    event: UiEvent,
    store: &Arc<dyn Store>,
    sid: &str,
    chat: &mut ChatView,
    queue_items: &mut Vec<(i64, String)>,
    running: &mut bool,
    cancelled: &mut bool,
    drain_pending: &mut bool,
    turn_gen: &mut u64,
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    evt_rx: &mut mpsc::Receiver<UiEvent>,
) {
    let mut skip_next_render = false;
    let mut follow = true;
    let mut notepad: Option<crate::notepad::NotepadView> = None;
    let _ = fold_ui_events(
        Some(event),
        chat,
        &opencoder_core::Config::default(),
        store,
        sid,
        queue_items,
        &mut false,
        &mut crate::queue_admitter::AdmitUiState::default(),
        running,
        cancelled,
        drain_pending,
        &mut skip_next_render,
        &mut follow,
        cmd_tx,
        cancel,
        turn_gen,
        evt_rx,
        &mut notepad,
        &mut None,
        &opencoder_session::QuestionHub::new(),
        &mut crate::reset_rebuild::ResetRebuildState::default(),
    )
    .await;
}

/// The shared opening: a turn in flight, its Done already armed the drain
/// loop over the stranded row (the natural Done re-sync). Returns the state
/// the gap tests branch from.
#[allow(clippy::too_many_arguments)]
struct GapState {
    chat: ChatView,
    running: bool,
    cancelled: bool,
    drain_pending: bool,
    turn_gen: u64,
    cmd_tx: mpsc::Sender<UiCmd>,
    cmd_rx: mpsc::Receiver<UiCmd>,
    cancel: CancellationToken,
    evt_rx: mpsc::Receiver<UiEvent>,
    queue_items: Vec<(i64, String)>,
}

async fn armed_then_cancelled(sid: &str) -> GapState {
    let store = seeded_store_with_queue_row(sid).await;
    let mut chat = ChatView {
        agent: "act".into(),
        ..Default::default()
    };
    let mut running = true;
    let mut cancelled = false;
    let mut drain_pending = false;
    let mut turn_gen = 0u64;
    let (cmd_tx, cmd_rx) = mpsc::channel::<UiCmd>(64);
    let mut cancel = CancellationToken::new();
    let (_evt_tx, mut evt_rx) = mpsc::channel::<UiEvent>(64);
    let mut queue_items: Vec<(i64, String)> = Vec::new();

    fold_ev(
        UiEvent::Session(SessionEvent::Done),
        &store,
        sid,
        &mut chat,
        &mut queue_items,
        &mut running,
        &mut cancelled,
        &mut drain_pending,
        &mut turn_gen,
        &cmd_tx,
        &mut cancel,
        &mut evt_rx,
    )
    .await;
    assert!(drain_pending, "precondition: the Done armed the drain");
    assert!(!queue_items.is_empty(), "mirror re-synced from the store");

    let mut child_runtime = empty_child_runtime();
    let mut follow = false;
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
    assert!(cancelled && chat.interrupt_latched, "cancel latched");

    GapState {
        chat,
        running,
        cancelled,
        drain_pending,
        turn_gen,
        cmd_tx,
        cmd_rx,
        cancel,
        evt_rx,
        queue_items,
    }
}

/// Gap A: a `Done` from the cancelled turn must kill a drain arm left over
/// from that same turn, so no later TurnDone can auto-commit the rows.
#[tokio::test]
async fn cancelled_done_clears_drain_arm() {
    let sid = "hard-cancel-done";
    let store = seeded_store_with_queue_row(sid).await;
    let GapState {
        mut chat,
        mut running,
        mut cancelled,
        mut drain_pending,
        mut turn_gen,
        cmd_tx,
        mut cmd_rx,
        mut cancel,
        mut evt_rx,
        mut queue_items,
    } = armed_then_cancelled(sid).await;

    fold_ev(
        UiEvent::Session(SessionEvent::Done),
        &store,
        sid,
        &mut chat,
        &mut queue_items,
        &mut running,
        &mut cancelled,
        &mut drain_pending,
        &mut turn_gen,
        &cmd_tx,
        &mut cancel,
        &mut evt_rx,
    )
    .await;

    assert!(!drain_pending, "cancelled Done must clear the drain arm");
    assert!(!cancelled, "cancelled flag consumed");
    assert!(!running, "no turn restarted");
    assert!(!queue_items.is_empty(), "rows stay visible in the mirror");
    assert!(
        cmd_rx.try_recv().is_err(),
        "no drain restart command may be sent"
    );
}

/// Gap B: the user Escs exactly between the turn's Done (which armed the
/// drain for the stranded rows) and its TurnDone. The stale TurnDone must
/// clear `cancelled` AND the armed drain — the arm belonged to a generation
/// the user cancelled — and must send nothing.
#[tokio::test]
async fn stale_turn_done_after_cancel_clears_drain_arm() {
    let sid = "hard-cancel-stale-td";
    let store = seeded_store_with_queue_row(sid).await;
    let GapState {
        mut chat,
        mut running,
        mut cancelled,
        mut drain_pending,
        mut turn_gen,
        cmd_tx,
        mut cmd_rx,
        mut cancel,
        mut evt_rx,
        mut queue_items,
    } = armed_then_cancelled(sid).await;

    fold_ev(
        UiEvent::TurnDone("plan".into(), 0),
        &store,
        sid,
        &mut chat,
        &mut queue_items,
        &mut running,
        &mut cancelled,
        &mut drain_pending,
        &mut turn_gen, // bumped to 1 by the cancel: the event's 0 is stale
        &cmd_tx,
        &mut cancel,
        &mut evt_rx,
    )
    .await;

    assert!(!drain_pending, "stale TurnDone must clear the armed drain");
    assert!(!cancelled, "stale TurnDone consumes the cancel flag");
    assert!(!running, "stale TurnDone must not start any turn");
    assert_eq!(
        chat.agent, "act",
        "stale TurnDone must not reassign the agent chip"
    );
    assert!(cmd_rx.try_recv().is_err(), "no command may be sent");
}

/// Gap C: with the latch set (user Esc'd earlier; the cancel flag itself was
/// already consumed by a later hand-off), an idle Done still re-syncs the
/// queue AND steer mirrors from the store — the panel keeps showing the
/// rows — but never arms the drain, so the matching TurnDone goes idle
/// instead of restarting it.
#[tokio::test]
async fn latched_done_resyncs_mirrors_but_never_arms() {
    let sid = "hard-cancel-latched";
    let store = seeded_store_with_queue_row(sid).await;
    admit_steer_row(&store, sid).await;
    let mut chat = ChatView {
        agent: "act".into(),
        // Esc'd earlier; a hand-off cleared `cancelled` but the latch holds.
        interrupt_latched: true,
        ..Default::default()
    };
    let mut running = true;
    let mut cancelled = false;
    let mut drain_pending = false;
    let mut turn_gen = 0u64;
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<UiCmd>(64);
    let mut cancel = CancellationToken::new();
    let (_evt_tx, mut evt_rx) = mpsc::channel::<UiEvent>(64);
    let mut queue_items: Vec<(i64, String)> = Vec::new();

    fold_ev(
        UiEvent::Session(SessionEvent::Done),
        &store,
        sid,
        &mut chat,
        &mut queue_items,
        &mut running,
        &mut cancelled,
        &mut drain_pending,
        &mut turn_gen,
        &cmd_tx,
        &mut cancel,
        &mut evt_rx,
    )
    .await;

    assert!(!queue_items.is_empty(), "queue mirror re-synced");
    assert!(!chat.steer_items.is_empty(), "steer mirror re-synced");
    assert!(!drain_pending, "latched Done must NEVER arm the drain");
    assert!(!running, "latched Done goes idle");

    fold_ev(
        UiEvent::TurnDone("act".into(), turn_gen),
        &store,
        sid,
        &mut chat,
        &mut queue_items,
        &mut running,
        &mut cancelled,
        &mut drain_pending,
        &mut turn_gen,
        &cmd_tx,
        &mut cancel,
        &mut evt_rx,
    )
    .await;

    assert!(!drain_pending && !running);
    assert!(
        cmd_rx.try_recv().is_err(),
        "latched idle TurnDone must not restart the drain"
    );
    assert!(
        !queue_items.is_empty() && !chat.steer_items.is_empty(),
        "rows remain visible for the explicit submit"
    );
}

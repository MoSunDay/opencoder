//! Background gate of the two drain entries: while a detached (background)
//! subagent of the run is still pending, `idle_drain` and `drain_mode_step`
//! consume NOTHING (no queued row, no steer) and park the run -- the one
//! exception being an injected result, which ends the transcript with a User
//! message that `drain_mode_step` answers first. The sibling `drain_tests.rs`
//! covers the drain ordering itself; `steer.rs` covers the gated loop-top
//! steer claim.

use super::super::test_fixtures::{make_session, session_with_pending, session_with_queue};
use super::{drain_mode_step, idle_drain, DrainModeAction, IdleAction};
use opencoder_store::Delivery;

#[tokio::test]
async fn idle_drain_with_pending_background_leaves_queued_row_pending() {
    let (mut session, store, _token) = session_with_queue(&["/plan"]).await;
    session.background.spawn_started("call-1");

    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(
        matches!(action, IdleAction::WaitBackground),
        "a parked run consumes nothing: no queue pop, no Done"
    );
    let rows = store
        .pending_inputs(&session.id, Delivery::Queue)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "the queued row stays in the store");
    assert!(rows[0].promoted_seq.is_none(), "not promoted either");
    assert!(
        session.messages.is_empty(),
        "nothing was recorded into the transcript"
    );
    assert_eq!(
        session.agent.name, "act",
        "the bare mode switch was not applied while parked"
    );

    // Once the result was delivered the gate opens and the row is consumed.
    session.background.mark_delivered("call-1");
    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(
        matches!(action, IdleAction::SkipLlm),
        "bare command applied"
    );
    assert_eq!(session.agent.name, "plan");
}

#[tokio::test]
async fn drain_mode_step_with_pending_background_leaves_queued_row_pending() {
    let (mut session, store, _token) = session_with_queue(&["/plan"]).await;
    session.background.spawn_started("call-1");

    let action = drain_mode_step(&mut session, &mut |_| {}, None)
        .await
        .unwrap();
    assert!(
        matches!(action, DrainModeAction::WaitBackground),
        "an answered transcript parks again without consuming the queue"
    );
    let rows = store
        .pending_inputs(&session.id, Delivery::Queue)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "the queued row stays in the store");
    assert!(rows[0].promoted_seq.is_none(), "not promoted either");
    assert!(session.messages.is_empty(), "nothing recorded");
    assert_eq!(session.agent.name, "act", "mode switch still pending");

    session.background.mark_delivered("call-1");
    let action = drain_mode_step(&mut session, &mut |_| {}, None)
        .await
        .unwrap();
    assert!(
        matches!(action, DrainModeAction::ConsumeNext),
        "bare command applied: loop back for the next item"
    );
    assert_eq!(session.agent.name, "plan");
}

#[tokio::test]
async fn drain_mode_step_answers_injected_result_even_with_background_pending() {
    let (mut session, _store) = make_session("drain-bg-gate-answered").await;
    session.background.spawn_started("call-1");
    // The injected result ends the transcript with a User message: the model
    // answers it before the run waits on the next result.
    session
        .record(opencoder_core::Message::user(
            "n1",
            "child findings: all clear",
        ))
        .await;

    let action = drain_mode_step(&mut session, &mut |_| {}, None)
        .await
        .unwrap();
    assert!(
        matches!(action, DrainModeAction::Proceed),
        "the injected result is answered first, even with more results pending"
    );
}

#[tokio::test]
async fn idle_drain_parks_instead_of_claiming_pending_steer() {
    let (mut session, store, _token) = session_with_pending().await;
    session.background.spawn_started("call-1");

    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(
        matches!(action, IdleAction::WaitBackground),
        "the pending steer does not wake the boundary into a Continue"
    );
    let steers = store
        .pending_inputs(&session.id, Delivery::Steer)
        .await
        .unwrap();
    let queued = store
        .pending_inputs(&session.id, Delivery::Queue)
        .await
        .unwrap();
    assert_eq!(steers.len(), 1, "the steer row stays pending");
    assert_eq!(queued.len(), 1, "the queued row stays pending");
    assert!(steers[0].promoted_seq.is_none() && queued[0].promoted_seq.is_none());
    assert!(session.messages.is_empty(), "nothing recorded");

    // Gate open again: the steer is handled first (claimed at the loop top),
    // so the boundary continues without touching the queued row.
    session.background.mark_delivered("call-1");
    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(matches!(action, IdleAction::Continue));
    let queued = store
        .pending_inputs(&session.id, Delivery::Queue)
        .await
        .unwrap();
    assert_eq!(
        queued.len(),
        1,
        "queued row still waits for the steer's turn"
    );
}

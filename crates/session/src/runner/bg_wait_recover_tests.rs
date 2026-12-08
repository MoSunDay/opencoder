//! Store-backed recovery of background results whose `Done` never reached
//! the parent loop (`bg_recover` + the `wait_with_grace` poll): a pending id
//! whose task row is terminal is rebuilt from the row and injected through
//! the normal delivery path after the grace window, while parked results and
//! still-running rows are left alone, and a late duplicate `Done` is dropped.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use opencoder_store::{Store, SubagentStatus, SubagentTaskRecord};

use super::super::bg::Incoming;
use super::super::bg_recover::{done_from_row, is_terminal, recover_due, CANCELLED_PLACEHOLDER};
use super::super::test_fixtures::make_session;
use super::bg_wait_tests::{done, guards, plain_session, statuses};
use super::{wait_with_grace, WaitOutcome};
use crate::SessionState;

fn record(id: &str, name: Option<&str>) -> SubagentTaskRecord {
    SubagentTaskRecord {
        task_id: id.into(),
        name: name.map(Into::into),
        parent_session_id: String::new(),
        child_session_id: format!("sub-{id}"),
        parent_message_id: None,
        agent: "explore".into(),
        prompt: "walk".into(),
        result: None,
        status: SubagentStatus::Running,
        ok: None,
        started_at: 0,
        completed_at: None,
    }
}

/// Seed a `Running` task row for `id` under the session's store, plus the
/// child session row the task FK requires (the live path seeds both).
async fn seed_task(store: &Arc<dyn Store>, parent: &str, id: &str, name: Option<&str>) {
    store
        .create_session(&opencoder_store::SessionMeta {
            id: format!("sub-{id}"),
            title: Some("test".into()),
            agent: Some("explore".into()),
            model: Some("m/g".into()),
            workdir_hash: None,
            created_at: 0,
            updated_at: 0,
            summary: None,
            summary_seq: None,
            summary_images: vec![],
            handoff_seq: None,
            handoff_plan: None,
            skill: None,
            task_type: Some(opencoder_store::TASK_TYPE_SUBAGENT.to_string()),
            requirement: None,
            kind: None,
        })
        .await
        .unwrap();
    let mut rec = record(id, name);
    rec.parent_session_id = parent.into();
    store.create_subagent_task(&rec).await.unwrap();
}

/// Run one `wait_with_grace` to completion and return `(outcome, events)`.
/// The receiver belongs to the run armed by the caller (`begin_run` clears
/// the pending set and the stash, so it must not run inside the wait).
async fn park(
    session: &mut SessionState,
    rx: &mut tokio::sync::mpsc::Receiver<Incoming>,
    grace: Duration,
) -> (WaitOutcome, Vec<crate::runner::SessionEvent>) {
    let (mut doom, mut failures, mut bash_first) = guards();
    let mut events = Vec::new();
    let out = tokio::time::timeout(
        Duration::from_secs(10),
        wait_with_grace(
            session,
            &HashMap::new(),
            &mut |ev| events.push(ev),
            rx,
            &mut super::super::compact_step::TurnGuards::new(
                &mut doom,
                &mut failures,
                &mut bash_first,
            ),
            grace,
        ),
    )
    .await
    .expect("the wait must settle")
    .unwrap();
    (out, events)
}

// ---- pure row mapping ----

#[test]
fn is_terminal_covers_completed_failed_and_cancelled_only() {
    assert!(is_terminal(&SubagentStatus::Completed));
    assert!(is_terminal(&SubagentStatus::Failed));
    assert!(is_terminal(&SubagentStatus::Cancelled));
    assert!(!is_terminal(&SubagentStatus::Running));
    assert!(
        !is_terminal(&SubagentStatus::Unknown),
        "unknown is in-flight"
    );
}

/// `is_error` follows the STATUS, not the stored `ok` flag: a cancel/timeout
/// overwrite can leave `Cancelled` with the child's self-reported text.
#[test]
fn done_from_row_follows_status_not_the_ok_flag() {
    let mut row = record("call-1", Some("scout"));
    row.status = SubagentStatus::Cancelled;
    row.result = Some("self-reported".into());
    row.ok = Some(true);
    let d = done_from_row(&row, true);
    assert_eq!(d.call_id, "call-1");
    assert_eq!(d.name.as_deref(), Some("scout"));
    assert!(
        d.persisted,
        "a stored result with readback keeps the pointer"
    );
    assert!(
        d.output.is_error,
        "Cancelled is an error regardless of `ok`"
    );
    assert_eq!(d.output.content, "self-reported");

    row.status = SubagentStatus::Completed;
    row.ok = Some(false);
    let d = done_from_row(&row, true);
    assert!(
        !d.output.is_error,
        "Completed is a result regardless of `ok`"
    );

    row.status = SubagentStatus::Cancelled;
    row.result = None;
    let d = done_from_row(&row, false);
    assert!(d.output.is_error);
    assert_eq!(d.output.content, CANCELLED_PLACEHOLDER);
    assert!(!d.persisted, "no readback tool, no pointer");
}

// ---- recover_due ----

/// No store attached: recovery has nothing to reconcile and stays out of the
/// way (the live `Done` path is unaffected).
#[tokio::test]
async fn recover_due_without_a_store_returns_none() {
    let session = plain_session();
    session.background.spawn_started("call-1");
    let mut seen = HashMap::new();
    assert!(recover_due(&session, &mut seen, Duration::ZERO)
        .await
        .is_none());
}

/// A still-running row is never recovered, even past the grace window.
#[tokio::test]
async fn recover_due_ignores_a_running_row() {
    let (session, store) = make_session("bg-recover-running").await;
    seed_task(&store, &session.id, "call-1", None).await;
    session.background.begin_run();
    session.background.spawn_started("call-1");
    let mut seen = HashMap::new();
    assert!(recover_due(&session, &mut seen, Duration::ZERO)
        .await
        .is_none());
    assert!(session.background.is_pending("call-1"), "still pending");
}

/// The grace clock: the first poll only starts it, the row is recovered once
/// it has been terminal for `grace` without a `Done`.
#[tokio::test]
async fn recover_due_waits_out_the_grace_window() {
    let (session, store) = make_session("bg-recover-grace").await;
    seed_task(&store, &session.id, "call-1", None).await;
    store
        .complete_subagent_task(&session.id, "call-1", "row findings", true)
        .await
        .unwrap();
    session.background.begin_run();
    session.background.spawn_started("call-1");
    let mut seen = HashMap::new();
    assert!(
        recover_due(&session, &mut seen, Duration::from_millis(300))
            .await
            .is_none(),
        "the first poll only starts the clock"
    );
    tokio::time::sleep(Duration::from_millis(350)).await;
    let d = recover_due(&session, &mut seen, Duration::from_millis(300))
        .await
        .expect("terminal past the grace window is recovered");
    assert_eq!(d.call_id, "call-1");
    assert_eq!(d.output.content, "row findings");
    assert!(!d.output.is_error);
}

/// A result parked in the stash is NOT recovered: its row is terminal too,
/// but it is already in hand and is injected in a round of its own.
#[tokio::test]
async fn recover_due_skips_results_parked_in_the_stash() {
    let (session, store) = make_session("bg-recover-parked").await;
    seed_task(&store, &session.id, "call-1", None).await;
    store
        .complete_subagent_task(&session.id, "call-1", "row text", true)
        .await
        .unwrap();
    session.background.begin_run();
    session.background.spawn_started("call-1");
    session
        .background
        .stash_done(done("call-1", "parked text", false));
    let mut seen = HashMap::new();
    assert!(
        recover_due(&session, &mut seen, Duration::ZERO)
            .await
            .is_none(),
        "a parked result is left for the normal delivery order"
    );
    assert!(session.background.is_pending("call-1"), "still pending");
}

/// One recovered result per poll, oldest launch first: delivery is serial,
/// so the caller injects one and the next poll picks the next.
#[tokio::test]
async fn recover_due_returns_one_result_per_poll_in_launch_order() {
    let (session, store) = make_session("bg-recover-order").await;
    seed_task(&store, &session.id, "call-a", None).await;
    seed_task(&store, &session.id, "call-b", None).await;
    store
        .complete_subagent_task(&session.id, "call-a", "a findings", true)
        .await
        .unwrap();
    store
        .complete_subagent_task(&session.id, "call-b", "b findings", true)
        .await
        .unwrap();
    // `started_at` decides the order; both rows were seeded in the same ms,
    // so pin it explicitly through the store's own ordering (seq).
    session.background.begin_run();
    session.background.spawn_started("call-b");
    session.background.spawn_started("call-a");
    let mut seen = HashMap::new();
    let first = recover_due(&session, &mut seen, Duration::ZERO)
        .await
        .expect("one result per poll");
    session.background.mark_delivered(&first.call_id);
    let second = recover_due(&session, &mut seen, Duration::ZERO)
        .await
        .expect("the next poll picks the next result");
    assert_ne!(first.call_id, second.call_id);
    assert_eq!(
        first.call_id, "call-a",
        "the row created first (lowest seq) is recovered first"
    );
    assert_eq!(second.call_id, "call-b");
    session.background.mark_delivered(&second.call_id);
    assert!(
        recover_due(&session, &mut seen, Duration::ZERO)
            .await
            .is_none(),
        "nothing is pending anymore"
    );
}

// ---- wait_with_grace ----

/// The end-to-end contract: a terminal row whose `Done` never came is
/// injected by the parked wait and the run proceeds on it.
#[tokio::test]
async fn wait_recovers_a_terminal_row_and_injects_it() {
    let (mut session, store) = make_session("bg-recover-wait").await;
    seed_task(&store, &session.id, "call-1", Some("scout")).await;
    store
        .complete_subagent_task(&session.id, "call-1", "row findings", true)
        .await
        .unwrap();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started("call-1");

    let (out, events) = park(&mut session, &mut rx, Duration::ZERO).await;
    assert_eq!(
        out,
        WaitOutcome::Proceed,
        "the recovered result is answered"
    );
    assert!(!hub.has_pending(), "the id is retired by the injection");
    assert_eq!(session.messages.len(), 1, "exactly one notification");
    assert_eq!(session.messages[0].text(), "row findings");
    assert_eq!(
        session.messages[0].display.as_deref(),
        Some("background subagent scout (call-1) finished"),
        "the announcement header names the stored alias"
    );
    let sts = statuses(&events);
    assert!(
        sts.iter()
            .any(|s| s.starts_with("waiting for 1 background")),
        "the wait parked before recovering: {sts:?}"
    );
    assert!(
        sts.iter()
            .any(|s| s.starts_with("background subagent ") && s.ends_with(" finished")),
        "the injection is announced: {sts:?}"
    );
}

/// A parked result wins over recovery: the wait injects what is already in
/// hand, never the (also terminal) row behind it.
#[tokio::test]
async fn wait_injects_a_parked_result_instead_of_recovering_its_row() {
    let (mut session, store) = make_session("bg-recover-parked-wait").await;
    seed_task(&store, &session.id, "call-1", None).await;
    store
        .complete_subagent_task(&session.id, "call-1", "row text", true)
        .await
        .unwrap();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started("call-1");
    hub.stash_done(done("call-1", "parked text", false));

    let (out, _) = park(&mut session, &mut rx, Duration::ZERO).await;
    assert_eq!(out, WaitOutcome::Proceed);
    assert_eq!(session.messages[0].text(), "parked text");
    assert!(!hub.has_pending());
}

/// The real `Done` may still arrive after recovery: it must be dropped, not
/// injected a second time.
#[tokio::test]
async fn wait_drops_a_late_done_for_an_already_recovered_id() {
    let (mut session, store) = make_session("bg-recover-late").await;
    seed_task(&store, &session.id, "call-1", None).await;
    store
        .complete_subagent_task(&session.id, "call-1", "row findings", true)
        .await
        .unwrap();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started("call-1");
    let (out, _) = park(&mut session, &mut rx, Duration::ZERO).await;
    assert_eq!(out, WaitOutcome::Proceed);
    assert_eq!(session.messages.len(), 1);

    hub.sender()
        .send(Incoming::Done(done("call-1", "late real result", false)))
        .await
        .unwrap();
    let (out, events) = park(&mut session, &mut rx, Duration::ZERO).await;
    assert_eq!(
        out,
        WaitOutcome::Redrain,
        "nothing new: the duplicate was dropped"
    );
    assert_eq!(session.messages.len(), 1, "no second notification");
    assert!(
        !statuses(&events)
            .iter()
            .any(|s| s.starts_with("background subagent ") && s.ends_with(" finished")),
        "no second injection announcement: {:?}",
        statuses(&events)
    );
}

/// A `Cancelled` row without result text recovers as the neutral
/// placeholder, so the model learns the child is gone instead of the run
/// parking forever.
#[tokio::test]
async fn wait_recovers_a_cancelled_row_as_a_placeholder() {
    let (mut session, store) = make_session("bg-recover-cancelled").await;
    seed_task(&store, &session.id, "call-1", None).await;
    store
        .cancel_subagent_task(&session.id, "call-1")
        .await
        .unwrap();
    let hub = session.background.clone();
    let mut rx = hub.begin_run();
    hub.spawn_started("call-1");
    let (out, _) = park(&mut session, &mut rx, Duration::ZERO).await;
    assert_eq!(out, WaitOutcome::Proceed);
    assert_eq!(session.messages[0].text(), CANCELLED_PLACEHOLDER);
    assert!(!hub.has_pending());
}

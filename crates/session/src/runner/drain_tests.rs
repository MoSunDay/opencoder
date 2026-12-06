//! Queue/drain-consumption tests extracted from `steer.rs` to keep that
//! file within the repository's per-file size gate.

use std::collections::HashMap;

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::steer::claim_steers;
use super::super::{
    run_loop,
    test_fixtures::{
        make_session, make_session_with_client, session_with_pending, session_with_queue,
    },
};
use super::{
    DrainModeAction, DrainOutcome, IdleAction, claim_one_queued, drain_mode_step, drain_one_queued,
    has_pending_queues, idle_drain, reabsorb_tail,
};
use crate::SessionEvent;
use opencoder_core::Role;
use opencoder_llm::{ChatRequest, LlmEvent};
use opencoder_store::Delivery;
use tokio_util::sync::CancellationToken;

// ---- Bug 1: drain_mode_step must Proceed on trailing Role::Tool ----

#[tokio::test]
async fn drain_mode_step_proceeds_when_transcript_ends_with_tool_result() {
    // Bug 1: after a tool call executes in drain_mode, the transcript ends
    // with Role::Tool. drain_mode_step must return Proceed (not Idle) so
    // the model processes the tool result instead of stranding it.
    let (mut session, _store) = make_session("drain-tool-test").await;

    session.messages.push(opencoder_core::Message {
        provider_state: None,
        display: None,
        id: "tool-1".into(),
        role: Role::Tool,
        blocks: vec![],
        model: None,
        agent: None,
        usage: opencoder_core::MessageUsage::default(),
        created_at: 0,
        synthetic: false,
    });

    let action = drain_mode_step(&mut session, &mut |_| {}, None)
        .await
        .unwrap();
    assert!(matches!(action, DrainModeAction::Proceed));
}

#[tokio::test]
async fn drain_mode_step_idles_when_transcript_ends_with_assistant() {
    let (mut session, _store) = make_session("drain-asst-test").await;

    session
        .messages
        .push(opencoder_core::Message::assistant("asst-1"));

    let action = drain_mode_step(&mut session, &mut |_| {}, None)
        .await
        .unwrap();
    assert!(matches!(action, DrainModeAction::Idle));
}

#[tokio::test]
async fn has_pending_queues_returns_true_when_turn_cancel_fired() {
    let (session, _store, token) = session_with_pending().await;
    // Fire turn_cancel — the peek must still detect the pending queue.
    token.lock().unwrap().cancel();

    let result = has_pending_queues(&session).await;
    assert!(
        result,
        "has_pending_queues must detect pending queues even when turn_cancel is fired"
    );
}

#[tokio::test]
async fn claim_one_queued_claims_even_when_turn_cancel_fired() {
    let (mut session, _store, token) = session_with_pending().await;
    // Pre-fire turn_cancel: claim_one_queued must still pop the queue.
    token.lock().unwrap().cancel();

    let result = claim_one_queued(&mut session, &mut |_| {}).await;
    let (seq, input) =
        result.expect("claim_one_queued must pop the pending queue even when turn_cancel is fired");
    assert_eq!(input.prompt, "queued");
    assert!(seq > 0);
}

// ---- drain_one_queued: single-pop semantics ----
#[tokio::test]
async fn drain_one_queued_bare_control_cmd_returns_control_cmd() {
    let (mut session, store, _token) = session_with_queue(&["/plan"]).await;
    let mut events = Vec::new();
    let outcome = drain_one_queued(&mut session, &mut |e| events.push(e))
        .await
        .unwrap();
    assert!(
        matches!(outcome, DrainOutcome::ControlCmd),
        "bare /plan should return ControlCmd, got {outcome:?}"
    );
    // The command was applied at the idle boundary: agent switched and the
    // AgentSwitch event emitted (this is the delayed-application point for
    // mode commands admitted while running).
    assert_eq!(
        session.agent.name, "plan",
        "bare /plan applied -> agent plan"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, crate::SessionEvent::AgentSwitch(a) if a == "plan")),
        "AgentSwitch(plan) must be emitted on consumption, got {events:?}"
    );
    let meta = store.get_session("drain-test").await.unwrap().unwrap();
    assert_eq!(
        meta.agent.as_deref(),
        Some("plan"),
        "agent switch persisted at consumption"
    );
    // Queue should still have zero items after one pop.
    let outcome2 = drain_one_queued(&mut session, &mut |e| events.push(e))
        .await
        .unwrap();
    assert!(
        matches!(outcome2, DrainOutcome::Empty),
        "empty queue should return Empty, got {outcome2:?}"
    );
}

#[tokio::test]
async fn drain_one_queued_real_prompt_returns_prompt() {
    let (mut session, _store, _token) = session_with_queue(&["hello world"]).await;
    let outcome = drain_one_queued(&mut session, &mut |_| {}).await.unwrap();
    assert!(
        matches!(outcome, DrainOutcome::Prompt),
        "real prompt should return Prompt, got {outcome:?}"
    );
}

#[tokio::test]
async fn drain_one_queued_compound_returns_prompt() {
    let (mut session, _store, _token) = session_with_queue(&["/plan review"]).await;
    let outcome = drain_one_queued(&mut session, &mut |_| {}).await.unwrap();
    assert!(
        matches!(outcome, DrainOutcome::Prompt),
        "compound /plan review should return Prompt, got {outcome:?}"
    );
}

#[tokio::test]
async fn drain_one_queued_empty_queue_returns_empty() {
    let (mut session, _store, _token) = session_with_queue(&[]).await;
    let outcome = drain_one_queued(&mut session, &mut |_| {}).await.unwrap();
    assert!(
        matches!(outcome, DrainOutcome::Empty),
        "empty queue should return Empty, got {outcome:?}"
    );
}

#[tokio::test]
async fn drain_one_queued_compound_clear_context_returns_prompt() {
    // `/act_clear_context review` queued: the clear is applied and "review"
    // is recorded as a real prompt so the LLM runs it in the fresh context.
    let (mut session, _store, _token) = session_with_queue(&["/act_clear_context review"]).await;
    let outcome = drain_one_queued(&mut session, &mut |_| {}).await.unwrap();
    assert!(
        matches!(outcome, DrainOutcome::Prompt),
        "compound clear_context should return Prompt, got {outcome:?}"
    );
    // "review" was recorded as a user message (not the raw command).
    let has_review = session
        .messages
        .iter()
        .any(|m| m.role == Role::User && m.text().contains("review"));
    assert!(has_review, "'review' recorded as a user prompt");
    // Agent switched to act.
    assert_eq!(session.agent.name, "act");
}

// ---- idle_drain + hard-cancel regression (Fixes 1 & 2) ----

#[tokio::test]
async fn idle_drain_consumes_pending_queue() {
    let (mut session, store, _) = session_with_queue(&["late-msg"]).await;
    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(matches!(action, IdleAction::Continue));
    assert!(
        store
            .pending_inputs(&session.id, Delivery::Queue)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        session
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.text().contains("late-msg"))
    );
}

#[tokio::test]
async fn idle_drain_empty_queue_no_gate_returns_done() {
    let (mut session, _, _) = session_with_queue(&[]).await;
    assert!(matches!(
        idle_drain(&mut session, &mut |_| {}, None).await.unwrap(),
        IdleAction::Done
    ));
}

#[tokio::test]
async fn claim_one_queued_completes_under_hard_cancel() {
    let (mut session, store, _) = session_with_queue(&["survives-cancel"]).await;
    let hard = CancellationToken::new();
    hard.cancel();
    session.cancel = Some(hard);
    let (seq, input) = claim_one_queued(&mut session, &mut |_| {}).await.unwrap();
    assert_eq!(input.prompt, "survives-cancel");
    assert!(seq > 0);
    assert!(
        store
            .pending_inputs(&session.id, Delivery::Queue)
            .await
            .unwrap()
            .is_empty()
    );
}

// ---- Hard-cancel guards (cancel fired after claim must not apply items) ----

#[tokio::test]
async fn idle_drain_under_hard_cancel_keeps_queued_mode_cmd_pending() {
    // TUI scenario: plan session running, Tab submits "/act" (queue), then
    // Esc×2 hard-cancels before the idle boundary applies it. The guard must
    // leave the row pending so the next explicit submission re-applies it.
    let (mut session, store, _) = session_with_queue(&["/act"]).await;
    crate::control_cmd::apply(
        &mut session,
        &crate::control_cmd::ControlCmd::SwitchAgent("plan".into()),
        &mut |_| {},
    )
    .await
    .unwrap();
    let hard = CancellationToken::new();
    hard.cancel();
    session.cancel = Some(hard);

    let mut events: Vec<SessionEvent> = Vec::new();
    let action = idle_drain(&mut session, &mut |e| events.push(e), None)
        .await
        .unwrap();

    assert!(matches!(action, IdleAction::Done), "got {action:?}");
    assert_eq!(session.agent.name, "plan", "mode must not switch");
    let meta = store.get_session(&session.id).await.unwrap().unwrap();
    assert_eq!(meta.agent.as_deref(), Some("plan"), "store row unchanged");
    let pending = store
        .pending_inputs(&session.id, Delivery::Queue)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1, "/act must stay pending");
    assert_eq!(pending[0].prompt, "/act");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SessionEvent::AgentSwitch(_))),
        "no AgentSwitch allowed, got {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SessionEvent::QueueConsumed { .. })),
        "no QueueConsumed allowed (guard precedes the event), got {events:?}"
    );
}

#[tokio::test]
async fn drain_one_queued_under_hard_cancel_keeps_plain_prompt_pending() {
    // The guard covers plain prompts too, not just control commands.
    let (mut session, store, _) = session_with_queue(&["hello"]).await;
    let hard = CancellationToken::new();
    hard.cancel();
    session.cancel = Some(hard);

    let outcome = drain_one_queued(&mut session, &mut |_| {}).await.unwrap();
    assert!(matches!(outcome, DrainOutcome::Empty), "got {outcome:?}");
    let pending = store
        .pending_inputs(&session.id, Delivery::Queue)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1, "row must stay pending");
    assert_eq!(pending[0].prompt, "hello");
    assert!(
        pending[0].promoted_seq.is_none(),
        "row must be unpromoted for the next run"
    );
}

#[tokio::test]
async fn steer_batch_hard_cancel_unpromotes_remaining_mode_cmd() {
    // Run-loop level: two steers — "hello" (plain prompt) then "/act" (mode
    // switch). The on_event callback fires the hard cancel when the FIRST
    // SteerConsumed arrives, so the second item hits the mid-batch guard: it
    // must be unpromoted (not applied) and the run must end with
    // Status("interrupted") instead of switching modes.
    let (mut session, store) = make_session("steer-cancel-test").await;
    crate::control_cmd::apply(
        &mut session,
        &crate::control_cmd::ControlCmd::SwitchAgent("plan".into()),
        &mut |_| {},
    )
    .await
    .unwrap();
    for (i, p) in ["hello", "/act"].iter().enumerate() {
        store
            .admit_input(&opencoder_store::SessionInput {
                seq: None,
                id: format!("s-{i}"),
                session_id: session.id.clone(),
                delivery: Delivery::Steer,
                prompt: (*p).into(),
                images: vec![],
                admitted_seq: 0,
                promoted_seq: None,
                display_text: None,
            })
            .await
            .unwrap();
    }

    let hard = CancellationToken::new();
    session.cancel = Some(hard.clone());
    let mut events: Vec<SessionEvent> = Vec::new();
    {
        let token = hard.clone();
        let mut on_event = |e: SessionEvent| {
            if matches!(e, SessionEvent::SteerConsumed { .. }) {
                token.cancel();
            }
            events.push(e);
        };
        run_loop(&mut session, &HashMap::new(), &mut on_event, false)
            .await
            .unwrap();
    }

    assert_eq!(session.agent.name, "plan", "mode must not switch");
    let meta = store.get_session(&session.id).await.unwrap().unwrap();
    assert_eq!(meta.agent.as_deref(), Some("plan"), "store row unchanged");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SessionEvent::AgentSwitch(_))),
        "no AgentSwitch allowed, got {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, SessionEvent::Status(s) if s == "interrupted")),
        "interrupted status must be emitted, got {events:?}"
    );
    // First item consumed normally (SteerConsumed + recorded user turn)…
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, SessionEvent::SteerConsumed { .. }))
            .count(),
        1,
        "only the first steer is consumed, got {events:?}"
    );
    assert!(
        session
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.text().contains("hello"))
    );
    // …the second stays pending for the next explicit run.
    let pending = store
        .pending_inputs(&session.id, Delivery::Steer)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].prompt, "/act");
    assert!(
        pending[0].promoted_seq.is_none(),
        "row must be unpromoted for the next run"
    );
}

// ---- Background (detached) subagents keep the run alive at the idle boundary ----

#[tokio::test]
async fn idle_drain_parks_on_pending_background_instead_of_done() {
    let (mut session, _store) = make_session("drain-bg-park").await;
    session
        .messages
        .push(opencoder_core::Message::user("u1", "question"));
    session
        .messages
        .push(opencoder_core::Message::assistant("a1"));
    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(
        matches!(action, IdleAction::Done),
        "nothing pending: the run ends as before"
    );
    session.background.spawn_started("call-1");
    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(
        matches!(action, IdleAction::WaitBackground),
        "an answered transcript with detached subagents pending parks, no Done"
    );
    let action = drain_mode_step(&mut session, &mut |_| {}, None)
        .await
        .unwrap();
    assert!(matches!(action, DrainModeAction::WaitBackground));
}

#[tokio::test]
async fn drain_mode_answers_an_injected_result_before_waiting_again() {
    let (mut session, _store) = make_session("drain-bg-answered").await;
    session.background.spawn_started("call-1");
    // An injected background result ends the transcript with a User
    // message (the child's result text as the body): the model must answer
    // it before the run parks on the remaining work.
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
        "the injected result is answered first"
    );
}

// ---- Steer priority: steer + queued never share one provider request ----

#[tokio::test]
async fn idle_drain_prefers_pending_steer_and_leaves_queue_pending() {
    // One pending input per submission: with a steer AND a queued row both
    // pending, the idle boundary must not pop the queue — the steer is
    // claimed at the next loop top and submitted alone, and the queued row
    // follows at the boundary AFTER the steer's turn completed.
    let (mut session, store, _) = session_with_pending().await;
    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(
        matches!(action, IdleAction::Continue),
        "the pending steer keeps the run going (queue untouched)"
    );
    assert_eq!(
        store
            .pending_inputs(&session.id, Delivery::Queue)
            .await
            .unwrap()
            .len(),
        1,
        "queued row must stay pending behind the steer"
    );
    assert!(
        !session
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.text().contains("queued")),
        "the boundary must not record the queued input while a steer is pending"
    );

    // Steer absorbed (loop-top equivalent): the same boundary now pops the
    // queued row.
    let steers = claim_steers(&mut session).await;
    assert_eq!(steers.len(), 1, "steer absorbed first");
    let action = idle_drain(&mut session, &mut |_| {}, None).await.unwrap();
    assert!(matches!(action, IdleAction::Continue));
    assert!(
        store
            .pending_inputs(&session.id, Delivery::Queue)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        session
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.text().contains("queued"))
    );
}

#[tokio::test]
async fn drain_mode_step_prefers_pending_steer_and_leaves_queue_pending() {
    // Drain-mode pre-consume obeys the same priority: a steer admitted in the
    // gap since the loop-top claim wins over the queue pop.
    let (mut session, store, _) = session_with_pending().await;
    let action = drain_mode_step(&mut session, &mut |_| {}, None)
        .await
        .unwrap();
    assert!(
        matches!(action, DrainModeAction::ConsumeNext),
        "loop back so the loop-top claim absorbs the steer"
    );
    assert_eq!(
        store
            .pending_inputs(&session.id, Delivery::Queue)
            .await
            .unwrap()
            .len(),
        1,
        "queued row must stay pending behind the steer"
    );
    assert!(
        !session
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.text().contains("queued"))
    );
}

/// User messages carried by one provider request, in transcript order.
fn user_texts(req: &ChatRequest) -> Vec<String> {
    req.messages
        .iter()
        .filter(|m| m.role == Role::User)
        .map(|m| m.text().to_owned())
        .collect()
}

#[tokio::test]
async fn mid_round_steer_submitted_alone_queued_followup_waits_next_turn() {
    // Run-loop level regression: a steer admitted while the round in flight
    // is the one that ends at the idle boundary. The boundary must NOT pop
    // the queued row — otherwise the next request (which carries the steer)
    // would carry the queued text too. Expected request sequence:
    //   #1 "turn text"            (the explicit submit)
    //   #2 … + "steer-B"          (steer alone — queued-A still pending)
    //   #3 … + "queued-A"         (queue consumed one full turn later)
    let (mut session, store, client) = make_session_with_client("steer-queue-one-per-turn").await;
    let sid = session.id.clone();
    session
        .record(opencoder_core::Message::user("t1", "turn text"))
        .await;
    store
        .admit_input(&opencoder_store::SessionInput {
            seq: None,
            id: "q-0".into(),
            session_id: sid.clone(),
            delivery: Delivery::Queue,
            prompt: "queued-A".into(),
            images: vec![],
            admitted_seq: 0,
            promoted_seq: None,
            display_text: None,
        })
        .await
        .unwrap();

    // Hold round #1 in flight so the steer can be admitted mid-round,
    // deterministically before the idle boundary runs; after the release the
    // round completes cleanly (rounds #2/#3 fall back to the fixture default).
    let release = Arc::new(tokio::sync::Notify::new());
    client.queue_hang_then(
        release.clone(),
        vec![LlmEvent::Completed {
            text: "ok".into(),
            tool_calls: vec![],
            usage: None,
        }],
    );

    let events: Arc<std::sync::Mutex<Vec<SessionEvent>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_events = events.clone();
    let runner = tokio::spawn(async move {
        let mut sink = move |e: SessionEvent| {
            sink_events.lock().unwrap().push(e);
        };
        run_loop(
            &mut session,
            &std::collections::HashMap::new(),
            &mut sink,
            false,
        )
        .await
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    while client.call_count() < 1 {
        assert!(
            Instant::now() < deadline,
            "first provider call never started"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    store
        .admit_input(&opencoder_store::SessionInput {
            seq: None,
            id: "s-0".into(),
            session_id: sid,
            delivery: Delivery::Steer,
            prompt: "steer-B".into(),
            images: vec![],
            admitted_seq: 0,
            promoted_seq: None,
            display_text: None,
        })
        .await
        .unwrap();
    release.notify_one();

    tokio::time::timeout(Duration::from_secs(10), runner)
        .await
        .expect("run_loop must finish")
        .unwrap()
        .expect("run_loop must succeed");

    let reqs = client.requests();
    assert_eq!(
        reqs.len(),
        3,
        "exactly three provider rounds, got {}",
        reqs.len()
    );
    // Event contract: each pending input is consumed exactly once, the steer
    // FIRST, and the run ends with exactly one Done.
    let seen = events.lock().unwrap().clone();
    let find = |pred: &dyn Fn(&SessionEvent) -> bool| {
        seen.iter()
            .enumerate()
            .find(|(_, e)| pred(e))
            .map(|(i, _)| i)
    };
    let steer_at = find(
        &|e| matches!(e, SessionEvent::SteerConsumed { text, .. } if text.contains("steer-B")),
    )
    .expect("steer consumed exactly once");
    let queue_at = find(
        &|e| matches!(e, SessionEvent::QueueConsumed { text, .. } if text.contains("queued-A")),
    )
    .expect("queued input consumed exactly once");
    assert_eq!(
        seen.iter()
            .filter(|e| matches!(e, SessionEvent::SteerConsumed { .. }))
            .count(),
        1
    );
    assert_eq!(
        seen.iter()
            .filter(|e| matches!(e, SessionEvent::QueueConsumed { .. }))
            .count(),
        1
    );
    assert!(
        steer_at < queue_at,
        "steer must be consumed before the queued input, got {seen:?}"
    );
    assert!(
        find(&|e| matches!(e, SessionEvent::Done)).is_some(),
        "run must end with Done, got {seen:?}"
    );

    let r0 = user_texts(&reqs[0]);
    let r1 = user_texts(&reqs[1]);
    let r2 = user_texts(&reqs[2]);
    assert!(
        r0.iter().any(|t| t.contains("turn text")),
        "request #1 carries the explicit submit, got {r0:?}"
    );
    assert!(
        r1.iter().any(|t| t.contains("steer-B")) && !r1.iter().any(|t| t.contains("queued-A")),
        "request #2 carries the steer ALONE — the queued row must wait, got {r1:?}"
    );
    assert!(
        r2.iter().any(|t| t.contains("queued-A")),
        "request #3 carries the queued follow-up after the steer's turn, got {r2:?}"
    );
}

#[tokio::test]
async fn bare_command_steer_ends_run_queue_waits_for_reabsorb_tail() {
    // Combination sequence: a bare control-command steer ("/act" on a plan
    // session) plus a queued prompt. The boundary applies the mode switch
    // and ends the run with Done WITHOUT popping the queue; entry's
    // reabsorb_tail then consumes the queued row as its own (single) turn.
    let (mut session, store, client) =
        make_session_with_client("steer-bare-cmd-queue-reabsorb").await;
    let sid = session.id.clone();
    crate::control_cmd::apply(
        &mut session,
        &crate::control_cmd::ControlCmd::SwitchAgent("plan".into()),
        &mut |_| {},
    )
    .await
    .unwrap();
    for (id, delivery, prompt) in [
        ("s-0", Delivery::Steer, "/act"),
        ("q-0", Delivery::Queue, "queued-A"),
    ] {
        store
            .admit_input(&opencoder_store::SessionInput {
                seq: None,
                id: id.into(),
                session_id: sid.clone(),
                delivery,
                prompt: prompt.into(),
                images: vec![],
                admitted_seq: 0,
                promoted_seq: None,
                display_text: None,
            })
            .await
            .unwrap();
    }

    let events: Arc<std::sync::Mutex<Vec<SessionEvent>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_events = events.clone();
    let mut sink = move |e: SessionEvent| {
        sink_events.lock().unwrap().push(e);
    };
    // First run: absorbs the bare-command steer batch and stops (Done).
    run_loop(&mut session, &HashMap::new(), &mut sink, true)
        .await
        .unwrap();
    assert_eq!(session.agent.name, "act", "mode switched inline");
    assert_eq!(
        store
            .pending_inputs(&sid, Delivery::Queue)
            .await
            .unwrap()
            .len(),
        1,
        "the queued row must NOT be popped by the bare-command boundary"
    );
    assert_eq!(
        client.call_count(),
        0,
        "a bare-command steer batch fires no LLM call"
    );

    // Entry's bounded re-absorb: the queued row becomes its own turn.
    reabsorb_tail(&mut session, &HashMap::new(), &mut sink)
        .await
        .unwrap();

    assert!(
        store
            .pending_inputs(&sid, Delivery::Queue)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        client.call_count(),
        1,
        "the queued row drives exactly one provider round, got {}",
        client.call_count()
    );
    let r0 = user_texts(&client.requests()[0]);
    assert!(
        r0.iter().any(|t| t.contains("queued-A")) && !r0.iter().any(|t| t.contains("/act")),
        "request carries the queued text only — the bare command never leaks, got {r0:?}"
    );
    let seen = events.lock().unwrap().clone();
    let steer_at = seen
        .iter()
        .position(|e| matches!(e, SessionEvent::SteerConsumed { .. }))
        .expect("steer consumed");
    let queue_at = seen
        .iter()
        .position(|e| matches!(e, SessionEvent::QueueConsumed { .. }))
        .expect("queued input consumed");
    assert!(
        steer_at < queue_at,
        "steer consumption precedes queue consumption, got {seen:?}"
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, SessionEvent::AgentSwitch(a) if a == "act")),
        "AgentSwitch(act) emitted at the boundary, got {seen:?}"
    );
    // Two runs = two terminal Dones: the bare-command boundary ends the
    // first run, the reabsorb run ends after answering the queued row.
    assert_eq!(
        seen.iter()
            .filter(|e| matches!(e, SessionEvent::Done))
            .count(),
        2,
        "one Done per run (boundary + reabsorb), got {seen:?}"
    );
}

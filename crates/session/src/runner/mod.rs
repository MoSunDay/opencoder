use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use futures::stream::{FuturesUnordered, StreamExt};
use futures::FutureExt;
use opencoder_core::{
    message::now_ms, resolve_agent, AgentKind, ContentBlock, Message, MessageUsage, Role, ToolArc,
    ToolOutput,
};
use opencoder_llm::ChatStream;
use opencoder_store::{SessionEventRecord, SubagentStatus, SubagentTaskRecord};
use serde_json::Value;
use std::panic::AssertUnwindSafe;

// run_loop_one_shot: every primary run ends with the one-shot skill clear.
use crate::skill_lifecycle::run_loop_one_shot;
use crate::SessionState;
use registry::build_full_registry;

pub(crate) mod bg;
mod bg_recover;
pub mod bg_shell;
mod bg_wait;
mod compact_step;
mod dedup;
mod drain;
mod event;
mod execute;
#[cfg(test)]
#[path = "exit_drain_tests.rs"]
mod exit_drain_tests;
mod input_recovery;
mod llm_call;
mod registry;
pub(crate) mod sidecar;
mod steer;
mod subagent;
mod subagent_name;
mod supervise;
#[cfg(test)]
#[path = "test_fixtures.rs"]
mod test_fixtures;

pub(crate) use bg::SubagentSink;
pub use event::SessionEvent;
use event::{Sink, DOOM_THRESHOLD};

use bg_wait::WaitOutcome;
use compact_step::{maybe_compact, TurnGuards};
use drain::{
    drain_mode_step, entry_drain_mode, idle_drain, reabsorb_tail, DrainModeAction, IdleAction,
    MAX_CONSUME_STREAK,
};
use execute::{execute_call, panic_message};
use llm_call::{core_usage, run_one_llm_call};
pub(crate) use steer::await_cancel;
use steer::{
    apply_steer_batch, claim_steers_after_background, is_turn_cancelled, reset_turn_cancel,
    SteerApplyOutcome,
};

/// Emit an event through the shared sink. Best-effort: a poisoned mutex (only
/// possible on panic inside a closure) drops the event rather than propagating.
fn emit(sink: &Sink<'_>, ev: SessionEvent) {
    if let Ok(mut g) = sink.lock() {
        // g: MutexGuard<&mut (dyn FnMut + Send)>; deref to the inner closure
        // reference and call it.
        (**g)(ev);
    } else {
        tracing::warn!(event = ?ev, "emit: sink mutex poisoned, event dropped");
    }
}

mod entry;
pub use entry::{run, run_with_images, run_with_registry};

/// Terminal-exit contract: every exit from this loop — each `Done` emission,
/// each `Error` emission, and each `?` propagation — applies the queued
/// round-boundary changes (`model_switch::apply_queued_model_switches`)
/// BEFORE its terminal `Done` / `Error` frame, so the receipts
/// (`ModelSwitch` / `ModelOverrideApplied` / `ConfigReloadApplied`) always
/// precede the frame that ends the stream and no entry survives into the
/// next turn, where it would silently overwrite a later idle change. Where
/// this loop emits `Status("interrupted")` itself the receipts precede it
/// too; the two deep helpers that emit it on their own (`llm_call` on a
/// mid-stream cancel, `compaction` on a cancelled summary) report it first,
/// and the receipts still land before the loop's terminal frame. The
/// frontend already committed the display and the config is on disk, so the
/// entries are applied, never discarded. The in-loop `Error` sites drain
/// inline; the `?` sites emit no terminal frame and are covered by the `Err`
/// branch of `skill_lifecycle::run_loop_one_shot`. The same rule binds the
/// steer-batch `Done` exit in the loop (the helper itself emits only the
/// hard-cancel pair) and the bare control-command exit in `entry`.
pub(crate) async fn run_loop(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    mut drain_mode: bool,
) -> Result<()> {
    let mut doom: VecDeque<String> = VecDeque::new();
    let mut tool_failures: crate::tool_guard::FailureMap = HashMap::new();
    // Tracks the first bash-timeout output in a consecutive run (paired with
    // the command's input) so subsequent timeouts for the SAME command can be
    // deduplicated (same PID / output file). Different commands start a new
    // streak so their distinct PIDs are preserved.
    let mut bash_timeout_first: Option<(String, Value)> = None;
    // Background (detached) subagents of THIS run report on a fresh channel
    // pair; the guard cancels whatever is still live when the run ends by any
    // exit, including `?` propagations (see `runner::bg`).
    let mut bg_rx = session.background.begin_run();
    let _bg_guard = crate::runner::bg::BackgroundGuard::new(session.background.clone());
    // Borrow the three turn-scoped locals per call site (fresh exclusive borrow).
    macro_rules! turn_guards {
        () => {
            TurnGuards::new(&mut doom, &mut tool_failures, &mut bash_timeout_first)
        };
    }

    let mut skip_llm = false;
    // Serial delivery hand-off: set when a background wait just injected a
    // result, so the pre-request delivery below is skipped ONCE and the next
    // parked result cannot ride the same request as the one just injected
    // (one result per LLM round). Consumed by the first request built after
    // it, wherever the loop goes in between.
    let mut bg_hold_deliver = false;
    // Park an idle exit on the background channel and act on the outcome: an
    // injected result goes to the model; a cancelled parent ends the loop
    // (terminal frames already emitted); a wake with nothing new sets
    // `skip_llm` so the next iteration re-enters the idle boundary (absorbing
    // the steer / queued input that woke the wait) instead of an empty turn.
    macro_rules! wait_background {
        () => {
            match bg_wait::settle_wait(
                session,
                registry,
                &mut *on_event,
                &mut bg_rx,
                &mut turn_guards!(),
            )
            .await?
            {
                WaitOutcome::Cancelled => break,
                WaitOutcome::Proceed => {
                    bg_hold_deliver = true;
                    continue;
                }
                WaitOutcome::Redrain => skip_llm = true,
            }
        };
    }
    // Consecutive drain-mode ConsumeNext steps without an intervening LLM
    // turn or steer absorption. A persistent claim failure mixed with
    // successful pending reads would otherwise hot-spin the loop; capping
    // the streak forces Done so the frontend resync can restart slowly.
    let mut consume_streak: u32 = 0;

    loop {
        // Interrupt check: if a cancellation was requested (web POST /interrupt),
        // stop cleanly at this turn boundary.
        if let Some(c) = &session.cancel {
            if c.is_cancelled() {
                bg_shell::cleanup_on_hard_cancel(session, &mut bg_rx, on_event).await;
                crate::model_switch::apply_queued_model_switches(session, on_event).await;
                on_event(SessionEvent::Status("interrupted".into()));
                // Terminal frame: without `Done` the SSE stream never closes
                // and the web console stays stuck in `streaming…` (busy) until
                // a manual reload — found by real-browser acceptance.
                on_event(SessionEvent::Done);
                break;
            }
        }
        // Capture+clear skip_llm from a previous bare-command drain.
        let skip = std::mem::replace(&mut skip_llm, false);

        // Safe Provider-Turn Boundary: promote any steers admitted since the
        // last turn. A steer is absorbed into history HERE.
        // Snapshot the child admission epoch before polling the store. A
        // commit racing this poll advances the epoch, so the final idle gate
        // cannot close until another boundary has observed the new input.
        let mut steer_epoch = session.steer_gate.as_ref().map(|gate| gate.epoch());
        let mut steer_recorded = false;
        // Gated claim: while detached subagents of this run are pending,
        // steers stay in the store; the parked loop absorbs them only after
        // every result was injected (see `claim_steers_after_background`).
        let steer_prompts = claim_steers_after_background(session).await;
        // Admissions committed while the store poll was running are either
        // already in `steer_prompts` or remain durable pending rows that the
        // idle late-peek below will see. Advancing the observed epoch here
        // avoids an unnecessary empty provider turn when the poll did claim
        // the racing input.
        if let Some(gate) = &session.steer_gate {
            steer_epoch = Some(gate.epoch());
        }
        if !steer_prompts.is_empty() {
            // Steer absorption is loop progress — reset the drain consume
            // streak so the cap only counts back-to-back no-progress steps.
            consume_streak = 0;
            match apply_steer_batch(session, &mut *on_event, &steer_prompts).await? {
                SteerApplyOutcome::Continue { recorded } => steer_recorded = recorded,
                // Hard cancel mid-batch (Status("interrupted") + Done already
                // emitted by the helper): end this run — the frontend resync
                // restarts as needed.
                SteerApplyOutcome::Cancelled => break,
                // Sentinel / bare-command-only batch: the terminal frame is
                // emitted HERE, never in the helper. Detached subagents still
                // pending keep the run alive (the drain invariant: the run
                // guard would cancel them and drop their results on `break`),
                // so the loop re-enters the idle boundary via `skip_llm` and
                // `Done` is emitted there once nothing is pending -- exactly
                // once, after every result was injected and answered.
                SteerApplyOutcome::Done => {
                    if session.background.has_pending() {
                        skip_llm = true;
                        continue;
                    }
                    crate::model_switch::apply_queued_model_switches(session, on_event).await;
                    on_event(SessionEvent::Done);
                    break;
                }
            }
        }
        // Drain-mode pre-consume: process queue before the first LLM call
        // (web drain_to_completion). Bare commands loop via continue.
        if drain_mode && steer_prompts.is_empty() {
            match drain_mode_step(session, &mut *on_event, steer_epoch).await? {
                DrainModeAction::Proceed => {
                    drain_mode = false;
                    consume_streak = 0;
                }
                DrainModeAction::ConsumeNext => {
                    consume_streak += 1;
                    if consume_streak >= MAX_CONSUME_STREAK {
                        tracing::warn!(
                            streak = consume_streak,
                            "drain consume streak exceeded cap; going idle"
                        );
                        crate::model_switch::apply_queued_model_switches(session, on_event).await;
                        on_event(SessionEvent::Done);
                        break;
                    }
                    continue;
                }
                DrainModeAction::Idle => {
                    crate::model_switch::apply_queued_model_switches(session, on_event).await;
                    on_event(SessionEvent::Done);
                    break;
                }
                // Detached subagents still running: park until they report.
                // Every wake (injected result or not) re-enters
                // `drain_mode_step`, which orders queued input, an injected
                // result and waiting again -- never `skip_llm` here. An
                // injected result arms the one-shot delivery hold so the
                // request it leads to carries that result alone.
                DrainModeAction::WaitBackground => {
                    match bg_wait::settle_wait(
                        session,
                        registry,
                        &mut *on_event,
                        &mut bg_rx,
                        &mut turn_guards!(),
                    )
                    .await?
                    {
                        WaitOutcome::Cancelled => break,
                        WaitOutcome::Proceed => bg_hold_deliver = true,
                        WaitOutcome::Redrain => {}
                    }
                    continue;
                }
            }
        }

        // Skip LLM: a bare control command was drained last idle boundary.
        if skip && !steer_recorded {
            match idle_drain(session, &mut *on_event, steer_epoch).await? {
                IdleAction::Continue => continue,
                IdleAction::SkipLlm => {
                    skip_llm = true;
                    continue;
                }
                IdleAction::Done => {
                    crate::model_switch::apply_queued_model_switches(session, on_event).await;
                    on_event(SessionEvent::Done);
                    break;
                }
                // Detached subagents still running: park until they report.
                IdleAction::WaitBackground => {
                    wait_background!();
                    continue;
                }
            }
        }

        // Second drain point: this is the last stop before the next request
        // is built, with no request in flight (the previous one completed at
        // the drain below). A model pick or a config save queued during TOOL
        // execution — the most common moment for a mid-turn `/model` — or
        // during the idle drain would otherwise wait a full extra request:
        // the next LLM call would still run on the old model, and the pick
        // would only be announced after it. Draining here keeps the "the
        // next request uses it" promise: compaction bookkeeping and the
        // upcoming `sync_request_model` both observe the new config, and the
        // announcement lands before `LlmRoundStart`. Empty queue → no-op, so
        // the drain after the completed request stays the only reporter for
        // picks queued while a request streamed.
        crate::model_switch::apply_queued_model_switches(session, on_event).await;

        crate::harness::prepare(session).await?;
        if session.harness.harness == opencoder_core::harness::Harness::Codex {
            reset_turn_cancel(session);
            let ran = crate::harness::codex::run_turn(session, on_event).await?;
            // External-harness turns have no in-process LLM boundary; their
            // completion is the earliest point a queued change can apply.
            crate::model_switch::apply_queued_model_switches(session, on_event).await;
            if ran {
                drain_mode = true;
                continue;
            }
            match idle_drain(session, on_event, steer_epoch).await? {
                IdleAction::Continue => continue,
                IdleAction::SkipLlm => {
                    skip_llm = true;
                    continue;
                }
                IdleAction::Done => {
                    crate::model_switch::apply_queued_model_switches(session, on_event).await;
                    on_event(SessionEvent::Done);
                    break;
                }
                // External-harness sessions have no `task` tool, so nothing
                // is ever pending here; the arm mirrors the in-process exits.
                IdleAction::WaitBackground => {
                    wait_background!();
                    continue;
                }
            }
        }

        // Hard-limit gate + automatic compaction for the request about to be
        // built; the same step runs between two injected background results.
        maybe_compact(session, registry, &mut *on_event, &mut turn_guards!()).await?;

        // Results of finished background subagents: every iteration that goes
        // on to build a request first delivers what arrived since the last
        // one -- at most one result (each injection runs its own compaction
        // evaluation; the rest are parked for later rounds). Skipped once
        // after a background wait injected a result: that one is the result
        // of THIS round, the next parked one belongs to the next round.
        if bg_hold_deliver {
            bg_hold_deliver = false;
        } else {
            bg_wait::deliver_pending(
                session,
                registry,
                &mut *on_event,
                &mut bg_rx,
                &mut turn_guards!(),
            )
            .await?;
        }

        session.sync_request_model(on_event);
        on_event(SessionEvent::LlmRoundStart {
            started_at_ms: now_ms(),
        });
        let turn = match run_one_llm_call(session, registry, on_event).await {
            Ok(t) => t,
            Err(e) => {
                on_event(SessionEvent::LlmRoundEnd);
                // A failed request still completed: a model picked or a
                // config saved during it applies now so the next request does
                // not repeat it on the model the user just moved away from.
                crate::model_switch::apply_queued_model_switches(session, on_event).await;
                on_event(SessionEvent::Error(format!("{e:#}")));
                return Err(e);
            }
        };
        // First of the two drain points: the request above is complete, so
        // a model pick or a config saved WHILE IT STREAMED takes effect now,
        // before the next request (later round or next turn) is built. The
        // loop top holds the second one (after tool execution); between them
        // the invariant holds: an in-flight request always runs on the model
        // and the generation parameters the display showed when it started,
        // and the runner reports each change before the request that uses it.
        crate::model_switch::apply_queued_model_switches(session, on_event).await;
        // Interrupt handling: turn-cancel (subagent steer) → reset + continue;
        // hard-cancel (web /stop) → break without persisting the empty turn
        // ("interrupted" status was already emitted by run_one_llm_call).
        if is_turn_cancelled(session) {
            on_event(SessionEvent::LlmRoundEnd);
            reset_turn_cancel(session);
            // A cancelled turn discards partial work the same way compaction
            // does: clear stale doom-loop signatures, tool-failure counts,
            // and bash-timeout dedup streaks so they don't false-trip after
            // the next steer resumes.
            doom.clear();
            tool_failures.clear();
            bash_timeout_first = None;
            continue;
        }
        if session.cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            on_event(SessionEvent::LlmRoundEnd);
            // Status("interrupted") came from run_one_llm_call; still owe the
            // terminal `Done` frame — without it the SSE stream never closes
            // and the console stays busy forever (real-browser acceptance).
            on_event(SessionEvent::Done);
            break;
        }
        let llm_call::LlmTurn {
            text,
            reasoning,
            tool_calls,
            usage,
            provider_state,
            model,
            interleaved_thinking,
        } = turn;
        // Streamline the completed assistant text before it is persisted and
        // re-sent as context. The live TextDelta stream already delivered the
        // verbatim original to the UI, so this only trims the stored +
        // future-context copy (fenced code is preserved verbatim).
        let text = crate::streamline::streamline(&text, &session.config.output_streamline);
        if let Some(u) = &usage {
            session.last_usage = u.clone();
        }

        let mut blocks: Vec<ContentBlock> = Vec::new();
        // Responses summaries remain visible on replay independently of the
        // Chat Completions interleaved-thinking option.
        // Interleaved thinking: persist reasoning_content into the assistant
        // message so it's sent back on subsequent requests. Only needed on
        // tool-call turns (DeepSeek-V4 requires this and returns 400 if
        // omitted; non-tool reasoning is ignored by the API anyway).
        let it_on = interleaved_thinking.unwrap_or(true);
        if !reasoning.is_empty() && (provider_state.is_some() || (it_on && !tool_calls.is_empty()))
        {
            blocks.push(ContentBlock::Reasoning { text: reasoning });
        }
        if !text.is_empty() {
            blocks.push(ContentBlock::Text { text });
        }
        for tc in &tool_calls {
            blocks.push(ContentBlock::ToolUse {
                id: tc.id.clone(),
                name: tc.name.clone(),
                input: tc.input.clone(),
            });
        }
        let mut assistant = Message::assistant(new_id());
        assistant.model = Some(model);
        assistant.agent = Some(session.agent.name.clone());
        assistant.blocks = blocks;
        assistant.provider_state = provider_state;
        assistant.usage = usage.as_ref().map(core_usage).unwrap_or_default();
        assistant.created_at = now_ms();
        if let Err(error) = session.record_checked(assistant).await {
            crate::model_switch::apply_queued_model_switches(session, on_event).await;
            on_event(SessionEvent::LlmRoundEnd);
            on_event(SessionEvent::Error(format!(
                "persist assistant response: {error:#}"
            )));
            return Err(error);
        }
        if let Some(u) = &usage {
            on_event(SessionEvent::LlmUsage {
                total_tokens: u.total_tokens,
                input_tokens: u.input_tokens,
                output_tokens: u.output_tokens,
            });
        }

        if tool_calls.is_empty() {
            on_event(SessionEvent::LlmRoundEnd);
            // Late turn-cancel: capture an interrupt fired during
            // record().await above so it does not strand a queued input
            // via the biased select in idle_drain → claim_one_queued.
            if is_turn_cancelled(session) {
                reset_turn_cancel(session);
                // A cancelled turn discards partial work the same way
                // compaction does: clear stale doom-loop signatures,
                // tool-failure counts, and bash-timeout dedup streaks so
                // they don't false-trip after the next steer resumes.
                doom.clear();
                tool_failures.clear();
                bash_timeout_first = None;
                continue;
            }
            // Idle boundary: pop exactly one queued follow-up. Bare control
            // commands set skip_llm for the next iteration; a real prompt
            // continues the outer loop for an LLM turn.
            match idle_drain(session, &mut *on_event, steer_epoch).await? {
                IdleAction::Continue => continue,
                IdleAction::SkipLlm => {
                    skip_llm = true;
                    continue;
                }
                IdleAction::Done => {
                    crate::model_switch::apply_queued_model_switches(session, on_event).await;
                    on_event(SessionEvent::Done);
                    break;
                }
                // Detached subagents still running: park until they report.
                IdleAction::WaitBackground => {
                    wait_background!();
                    continue;
                }
            }
        }

        // ---- Tool execution: independent tool calls run concurrently so that,
        // e.g., multiple subagent (`task`) dispatches overlap instead of
        // serializing. The shared `sink` wraps the borrowed FnMut in a Mutex so
        // concurrent futures can emit events safely (each emit is a fast push).
        // Results are re-sorted by original call index so the Tool message and
        // event replay stay deterministic regardless of completion order.
        let mut failure_tripped = false;
        // Doom-loop guard, evaluated over this turn's batch before any tool
        // runs. Terminal-exit contract: the queued changes apply first so the
        // receipts precede the Error frame.
        let doom_tripped = tool_calls.iter().any(|tc| {
            let sig = format!("{}:{}", tc.name, tc.input);
            doom.push_back(sig.clone());
            if doom.len() > DOOM_THRESHOLD {
                doom.pop_front();
            }
            doom.len() == DOOM_THRESHOLD && doom.iter().all(|s| s == &sig)
        });
        if doom_tripped {
            crate::model_switch::apply_queued_model_switches(session, on_event).await;
            on_event(SessionEvent::Error(format!(
                "doom-loop: same tool repeated {}x, stopping",
                DOOM_THRESHOLD
            )));
            // The assistant message carrying these `tool_use` blocks was
            // already persisted above. The chat API requires every `tool_use`
            // to be followed by a matching `tool_result`; omitting them makes
            // resuming the session fail with HTTP 400. Synthesize error
            // results for each call so history stays well-formed.
            let doom_blocks: Vec<ContentBlock> = tool_calls
                .iter()
                .map(|tc| ContentBlock::ToolResult {
                    tool_use_id: tc.id.clone(),
                    content: "doom-loop: tool execution skipped".to_string(),
                    is_error: true,
                    images: Vec::new(),
                })
                .collect();
            let doom_msg = Message {
                provider_state: None,
                display: None,
                id: new_id(),
                role: Role::Tool,
                blocks: doom_blocks,
                model: None,
                agent: None,
                usage: MessageUsage::default(),
                created_at: now_ms(),
                synthetic: false,
            };
            session.record(doom_msg).await;
            on_event(SessionEvent::LlmRoundEnd);
            return Err(anyhow!("doom-loop: same tool repeated {}x", DOOM_THRESHOLD));
        }
        let tool_blocks: Vec<ContentBlock> = {
            let sink: Sink = Arc::new(Mutex::new(&mut *on_event));
            // Announce every tool start up front, in call order.
            for tc in &tool_calls {
                emit(
                    &sink,
                    SessionEvent::ToolStart {
                        id: tc.id.clone(),
                        name: tc.name.clone(),
                        input: tc.input.clone(),
                    },
                );
            }
            let session_ref: &SessionState = session;
            let mut futs = FuturesUnordered::new();
            // `task` calls run inline by default: the loop below awaits the
            // whole batch before the run continues. Only an explicit
            // `background: true` detaches (`execute::background_requested`
            // reads the flag alone -- the batch size never changes the
            // routing); a detached child returns at once and reports through
            // the background hub.
            for (i, tc) in tool_calls.iter().enumerate() {
                let sink = Arc::clone(&sink);
                futs.push(async move {
                    tokio::task::yield_now().await;
                    // A panic inside a tool's `execute` must not propagate out
                    // of FuturesUnordered and abort the whole run_loop (it
                    // would strand in-flight subagent futures and leave DB
                    // tasks in `Running`). Catch it and convert to an error
                    // ToolResult, matching how execute_call itself reports
                    // failures (is_error: true).
                    let out = match AssertUnwindSafe(execute_call(tc, session_ref, registry, &sink))
                        .catch_unwind()
                        .await
                    {
                        Ok(o) => o,
                        Err(payload) => ToolOutput::err(format!(
                            "tool `{}` panicked: {}",
                            tc.name,
                            panic_message(&payload)
                        )),
                    };
                    (i, out)
                });
            }
            let mut results: Vec<(usize, ToolOutput)> = Vec::with_capacity(tool_calls.len());
            while let Some((i, out)) = futs.next().await {
                emit(
                    &sink,
                    SessionEvent::ToolEnd {
                        id: tool_calls[i].id.clone(),
                        name: tool_calls[i].name.clone(),
                        output: out.content.clone(),
                        is_error: out.is_error,
                        images: out.images.clone(),
                    },
                );
                results.push((i, out));
                // Drain the whole batch even under cancel: breaking would drop
                // in-flight subagent futures, skipping their SubagentEnd +
                // complete_subagent_task and leaving tool_use ids without
                // results. Cancelled tools resolve fast (select! / child.cancel),
                // and the run halts at the next run_loop top-of-loop check.
            }
            results.sort_by_key(|(i, _)| *i);
            // Deduplicate consecutive bash-timeout results: only the first
            // timeout in a streak shows its full message; subsequent ones
            // reuse the first content (same PID, same output file).
            dedup::dedup_consecutive_bash_timeouts(
                &tool_calls,
                &mut results,
                &mut bash_timeout_first,
            );
            // Tool-failure guard: track consecutive failures per tool name
            // and apply exponential backoff before continuing.
            {
                let tg = &session.config.tool_guard;
                if tg.max_consecutive_failures > 0 {
                    let mut max_delay = std::time::Duration::ZERO;
                    for &(i, ref out) in &results {
                        let (tripped, delay) = crate::tool_guard::record(
                            &mut tool_failures,
                            &tool_calls[i].name,
                            out.is_error,
                            tg,
                        );
                        if tripped {
                            failure_tripped = true;
                        }
                        if delay > max_delay {
                            max_delay = delay;
                        }
                    }
                    if !max_delay.is_zero() {
                        tokio::select! {
                            _ = tokio::time::sleep(max_delay) => {}
                            _ = await_cancel(session) => {}
                        }
                    }
                }
            }
            results
                .into_iter()
                .map(|(i, out)| ContentBlock::ToolResult {
                    tool_use_id: tool_calls[i].id.clone(),
                    content: out.content,
                    is_error: out.is_error,
                    images: out.images,
                })
                .collect()
        };
        // Turn-level interrupt (subagent steer): the tool batch was
        // interrupted. Record the tool results normally for history
        // integrity, then continue to absorb pending steers.
        let turn_was_interrupted = is_turn_cancelled(session);
        if turn_was_interrupted {
            reset_turn_cancel(session);
        }
        // Hard cancel mid-tool-batch: record every non-replayable tool result
        // so the transcript stays well-formed — dropping the whole tool message
        // (the old behavior) left its `tool_use` ids dangling and provoked a
        // provider HTTP 400 on the next turn. `task` tool_use ids whose
        // subagent is still replayable (Running/Cancelled in the store) stay
        // dangling on purpose: their results are backfilled by
        // replay_cancelled_tasks / resume_and_replay on the next user turn.
        // In-process continuation additionally hits the
        // reconcile_dangling_tool_uses safety net in run_with_registry.
        if session
            .cancel
            .as_ref()
            .map(|c| c.is_cancelled())
            .unwrap_or(false)
        {
            let replayable: HashSet<String> = match session.store.clone() {
                Some(store) => {
                    let records = store
                        .list_subagent_tasks(&session.id)
                        .await
                        .unwrap_or_default();
                    crate::dangling_tools::replayable_task_ids_from_records(&records)
                }
                // Store-less session: nothing can be replayed, so the batch's
                // results (task included) are all recorded.
                None => HashSet::new(),
            };
            let non_replayable: Vec<ContentBlock> = tool_blocks
                .into_iter()
                .filter(|b| match b {
                    ContentBlock::ToolResult { tool_use_id, .. } => {
                        !replayable.contains(tool_use_id)
                    }
                    _ => true,
                })
                .collect();
            if !non_replayable.is_empty() {
                let tool_msg = Message {
                    provider_state: None,
                    display: None,
                    id: new_id(),
                    role: Role::Tool,
                    blocks: non_replayable,
                    model: None,
                    agent: None,
                    usage: MessageUsage::default(),
                    created_at: now_ms(),
                    synthetic: false,
                };
                session.record(tool_msg).await;
            }
            bg_shell::cleanup_on_hard_cancel(session, &mut bg_rx, on_event).await;
            // Terminal-exit contract: apply what was queued while the tools
            // ran (a Save / pick during a long tool call) before the frames.
            crate::model_switch::apply_queued_model_switches(session, on_event).await;
            on_event(SessionEvent::LlmRoundEnd);
            on_event(SessionEvent::Status("interrupted".into()));
            // Terminal frame (same contract as the loop-head exit above).
            on_event(SessionEvent::Done);
            break;
        }
        let tool_msg = Message {
            provider_state: None,
            display: None,
            id: new_id(),
            role: Role::Tool,
            blocks: tool_blocks,
            model: None,
            agent: None,
            usage: MessageUsage::default(),
            created_at: now_ms(),
            synthetic: false,
        };
        session.record(tool_msg).await;
        on_event(SessionEvent::LlmRoundEnd);

        if turn_was_interrupted {
            continue;
        }

        // Tool-failure threshold: if any tool hit the consecutive-failure
        // limit, abort the turn to break the retry loop.
        if failure_tripped {
            let detail = crate::tool_guard::worst(&tool_failures)
                .map(|(n, c)| format!("'{n}' failed {c}x consecutively"))
                .unwrap_or_else(|| "threshold reached".into());
            crate::model_switch::apply_queued_model_switches(session, on_event).await;
            on_event(SessionEvent::Error(format!(
                "tool-failure guard: {detail}, stopping"
            )));
            return Err(anyhow!("tool-failure guard: {detail}"));
        }
    }
    Ok(())
}

pub fn new_id() -> String {
    ulid::Ulid::new().to_string()
}

pub async fn run_once(
    agent_name: &str,
    config: opencoder_core::Config,
    client: Arc<dyn ChatStream>,
    working_dir: std::path::PathBuf,
    prompt: String,
    on_event: impl FnMut(SessionEvent) + Send,
) -> Result<SessionState> {
    let agent = resolve_agent(agent_name)
        .or_else(|| resolve_agent("act"))
        .ok_or_else(|| anyhow!("no default agent"))?;
    let mut session = SessionState::new(new_id(), agent, config, client, working_dir);
    run(&mut session, prompt, on_event).await?;
    Ok(session)
}

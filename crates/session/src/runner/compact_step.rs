//! Per-request compaction step of the run loop: the manual-compaction hard
//! limit gate plus the automatic compaction with its bounded retry.
//!
//! Extracted from `run_loop` so the background-result path (`bg_wait`) can
//! run the very same step between two injected results: when several
//! detached subagents finish in one burst, each result is recorded and then
//! evaluated on its own, so one burst cannot blow the context window in a
//! single hop. The turn-scoped guards (doom signatures, tool-failure counts,
//! bash-timeout dedup) are passed in by reference because a compaction
//! invalidates exactly those three.

use std::collections::{HashMap, VecDeque};

use anyhow::{anyhow, Result};
use opencoder_core::ToolArc;
use serde_json::Value;

use crate::compaction;
use crate::runner::SessionEvent;
use crate::SessionState;

/// Turn-scoped bookkeeping the run loop keeps across iterations and a
/// compaction resets. Borrowed mutably for the duration of one step.
pub(super) struct TurnGuards<'a> {
    pub doom: &'a mut VecDeque<String>,
    pub tool_failures: &'a mut crate::tool_guard::FailureMap,
    pub bash_timeout_first: &'a mut Option<(String, Value)>,
}

impl<'a> TurnGuards<'a> {
    /// Borrow the run loop's three turn-scoped locals for one step.
    pub(super) fn new(
        doom: &'a mut VecDeque<String>,
        tool_failures: &'a mut crate::tool_guard::FailureMap,
        bash_timeout_first: &'a mut Option<(String, Value)>,
    ) -> Self {
        Self {
            doom,
            tool_failures,
            bash_timeout_first,
        }
    }

    /// Drop the doom signatures, tool-failure counts and bash-timeout dedup
    /// streak: all of them describe turns that no longer exist after a
    /// compaction (or a cancelled turn) and would false-trip afterwards.
    pub(super) fn clear(&mut self) {
        self.doom.clear();
        self.tool_failures.clear();
        *self.bash_timeout_first = None;
    }
}

/// Hard-limit gate + automatic compaction for the request about to be built.
/// No-op unless the transcript crosses the configured budget.
pub(super) async fn maybe_compact(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    on_event: &mut (dyn FnMut(SessionEvent) + Send),
    guards: &mut TurnGuards<'_>,
) -> Result<()> {
    // Hard-limit gate for manual compaction: with `compaction.auto`
    // off nothing will shrink the transcript, so a request past the
    // model's context window is a guaranteed 400/degradation. Abort the
    // run with an actionable hint instead. (Auto mode is handled below.)
    // Sidecar is exempt: its transcript is a borrowed parent snapshot
    // with auto-compaction deliberately forced off (runner/sidecar.rs),
    // so this gate would fail every question near the parent's window
    // with an unexecutable "/compact" hint - let a genuine provider
    // context-length error surface honestly instead.
    if session.agent.name != "sidecar"
        && !session.config.compaction.auto
        && compaction::exceeds_hard_limit(session)
    {
        crate::model_switch::apply_queued_model_switches(session, on_event).await;
        on_event(SessionEvent::Error(
            compaction::MANUAL_COMPACT_HINT.to_string(),
        ));
        return Err(anyhow!(compaction::MANUAL_COMPACT_HINT));
    }

    if !compaction::should_compact(session) {
        return Ok(());
    }
    // Retry compaction a few times (transient LLM failures like rate
    // limits are common) before giving up. On final failure return Err
    // so the caller decides what to do -- falling through to
    // run_one_llm_call with an over-budget transcript would guarantee
    // a context-length 400 and kill the session.
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0..=2u8 {
        match compaction::compact(session, registry, &mut *on_event).await {
            Ok(Some(summary)) => {
                on_event(SessionEvent::TranscriptReset(session.messages.clone()));
                on_event(SessionEvent::Compaction(summary));
                last_err = None;
                break;
            }
            Ok(None) => {
                // should_compact fired but there is nothing to
                // summarize: an empty or single-message transcript.
                // Two causes are possible: a stale reported usage
                // from before a transcript collapse (clear-context /
                // handoff now reset it), or a single message
                // so large that the estimate alone crosses the
                // compaction budget.
                //
                // The compaction budget is a threshold, not a hard
                // cap: if the current transcript still fits under the
                // provider context limit, proceed unchanged -- killing
                // the run here would strand a perfectly serviceable
                // fresh-start turn. Only fail when the request is
                // guaranteed to exceed the hard limit (nothing to
                // summarize AND nothing left to ship).
                if compaction::estimated_tokens(session) < session.effective_context_limit() {
                    tracing::warn!(
                        "compaction found nothing to summarize; transcript fits under the hard context limit, proceeding uncompacted"
                    );
                    break;
                }
                last_err = Some(anyhow!(
                    "transcript exceeds context window but compaction found nothing to summarize"
                ));
                break;
            }
            Err(e) if compaction::is_persist_failure(&e) => {
                // The summary LLM call already succeeded and the write
                // was retried with backoff; rerunning summarize cannot
                // fix storage.
                last_err = Some(e);
                break;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 2 {
                    on_event(SessionEvent::Status(format!(
                        "compaction retry {}/2",
                        attempt + 1
                    )));
                }
            }
        }
    }
    if let Some(e) = last_err {
        crate::model_switch::apply_queued_model_switches(session, on_event).await;
        on_event(SessionEvent::Error(format!("compaction failed: {e:#}")));
        return Err(e);
    }
    // Compaction replaced the transcript with a fresh summary, so
    // stale doom-loop signatures, tool-failure counts, and
    // bash-timeout dedup streaks from pre-compaction turns must be
    // cleared to avoid false trips after compaction.
    //
    // The `Ok(None)` + fits-under-limit break lands here too: the guards
    // are cleared although nothing was rewritten. Same as before the
    // extraction (the clear sat after the retry loop unconditionally).
    guards.clear();
    Ok(())
}

#[cfg(test)]
#[path = "compact_step_tests.rs"]
mod compact_step_tests;

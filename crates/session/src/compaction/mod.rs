use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use opencoder_core::{message::now_ms, ContentBlock, Message, Role, ToolArc};
use opencoder_llm::{estimate_messages, ChatRequest, LlmEvent};
use opencoder_store::{is_unreadable_storage, SessionPatch, Store};

use crate::prompt::{compaction_system_prompt, compaction_user_prompt};
use crate::runner::{await_cancel, SessionEvent};
use crate::SessionState;

/// Header line of the synthetic in-memory-only message that replaces the
/// compacted head of the transcript. Public so frontends can recognize the
/// summary message on replay and render its content (the folded conversation)
/// instead of discarding it as an opaque internal directive.
pub const SUMMARY_PREFIX: &str = "[Conversation summary so far]";

/// Decide whether to compact. Two signals are checked: the estimated tokens
/// of the transcript (works on round 1, before any usage) and the model-reported
/// usage from the last call (authoritative when present).
///
/// Triggers when either exceeds its budget, where the input budget is
/// `min(context_threshold, context_limit - reserved)` — so `reserved` actually
/// shrinks the usable window (it is no longer dead config).
pub fn should_compact(session: &SessionState) -> bool {
    let cfg = &session.config.compaction;
    if !cfg.auto {
        return false;
    }
    let context_limit = session.effective_context_limit();
    let reserved = cfg.reserved.min(context_limit.saturating_sub(1));
    let usable_input = context_limit.saturating_sub(reserved);
    let budget = cfg.context_threshold.min(usable_input);
    let estimated = estimated_tokens(session);
    let reported = reported_tokens(session);
    tracing::debug!(
        estimated,
        reported,
        budget,
        "should_compact: estimated vs reported vs budget"
    );
    if estimated >= budget {
        return true;
    }
    reported != 0 && reported >= budget
}

/// Hint emitted when a manual-compaction session crosses the hard context
/// limit: auto-compaction is off, so the run is aborted instead of silently
/// degrading. Tells the user exactly which lever to pull.
pub const MANUAL_COMPACT_HINT: &str =
    "context window exhausted: run /compact to summarize the transcript, or enable compaction.auto";

/// Hard-limit check that applies even when auto-compaction is OFF: the
/// transcript (estimated or model-reported) no longer fits the model's
/// context window at all, so the next request would 400/degrade. Unlike
/// `should_compact` this is not a threshold preference — it is a physical
/// limit of the configured model.
pub fn exceeds_hard_limit(session: &SessionState) -> bool {
    let context_limit = session.effective_context_limit();
    estimated_tokens(session) >= context_limit || {
        let reported = reported_tokens(session);
        reported != 0 && reported >= context_limit
    }
}

/// Estimated tokens of the conversation about to be sent (system + messages
/// + transient skill payload).
///
/// The global `~/.opencoder/AGENTS.md` ships in the system prompt (see
/// `build_system`), so its tokens count toward the compaction budget exactly
/// like any other context the model actually consumes.
///
/// The armed skill's body rides the payload as a transient message that is
/// never persisted to `session.messages`, so it is counted explicitly below;
/// omitting it made compaction fire late on large skills.
///
/// Also used by the runner's hard-limit gate: when compaction has nothing to
/// summarize, the request may still proceed if this estimate fits under the
/// provider context limit (the compaction budget is a threshold, not a cap).
pub(crate) fn estimated_tokens(session: &SessionState) -> u64 {
    let skill = session.skill_prompt_cloned();
    let mcp_status: Vec<_> = crate::mcp::pool::status_for(&session.id)
        .into_iter()
        .filter(|(name, _)| {
            session
                .config
                .enabled_mcp_servers_for(&session.agent.name, session.agent.mode)
                .iter()
                .any(|(enabled, _)| enabled == name)
        })
        .collect();
    let mcp = crate::prompt::mcp_section(&mcp_status);
    let agent = &session.agent;
    let cli = crate::prompt::cli_section(&session.config.enabled_cli_for(&agent.name, agent.mode));
    let runtime = crate::prompt::runtime_sections(mcp.as_deref(), cli.as_deref());
    let system = crate::prompt::build_session_system(
        session,
        runtime.as_deref(),
        session.skill_prompt_cloned().as_deref(),
    );
    let base = estimate_messages(&session.messages)
        .saturating_add(estimate(&system.text()))
        .saturating_add(
            crate::skill_context::tail_reminder(session)
                .map(|m| estimate(&m.text()))
                .unwrap_or(0),
        )
        .saturating_add(
            // The armed skill's body rides ONLY the first post-activation
            // LLM payload (never persisted), so
            // `estimate_messages(&session.messages)` cannot see it while it
            // is still undelivered — count it here or a large armed skill
            // pushes that first real payload past the budget (late
            // compaction, hard-limit gate over-admission).
            (!session.skill_body_delivered())
                .then(|| crate::skill_context::body_message(session))
                .flatten()
                .map(|m| estimate(&m.text()))
                .unwrap_or(0),
        );
    let registry = crate::tools::registry();
    let effective = session.effective_config();
    let tool_tokens = crate::tools::estimate_tool_schema_tokens_for_config(
        &session.agent,
        &effective,
        skill.as_deref(),
        &registry,
    );
    base.saturating_add(tool_tokens) as u64
}

fn estimate(s: &str) -> usize {
    opencoder_llm::estimate(s)
}

/// Provider-reported input tokens from the last call. Uses `input_tokens`
/// (not `total_tokens`) so output-heavy turns don't prematurely trip the
/// input budget. The value already includes the global instructions file
/// (it ships in the system prompt), so no adjustment is needed — it stays
/// consistent with the estimate path, which also counts it.
fn reported_tokens(session: &SessionState) -> u64 {
    session.last_usage.input_tokens
}

/// Backoff before retrying the compaction-metadata write. Every write failure
/// gets the same bounded retry: the common shape is transient (a page reads as
/// zero right after a rolled-back statement) and the summary is already in
/// memory, so retrying the write is far cheaper than rerunning the LLM
/// summarize call. A deterministic failure only costs this budget once.
const PERSIST_BACKOFF: [Duration; 2] = [Duration::from_millis(250), Duration::from_secs(1)];

/// The summary was produced but its durable write kept failing.
///
/// The summarizer is an LLM call that already succeeded; rerunning it
/// cannot fix storage, so the runner must not retry `compact` for this
/// class (the bounded write retry already happened).
#[derive(Debug, thiserror::Error)]
#[error("compaction summary was produced but could not be persisted")]
pub struct PersistFailure {
    #[source]
    source: anyhow::Error,
}

/// Whether `error` is the persistence marker (through anyhow context).
pub fn is_persist_failure(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<PersistFailure>().is_some())
}

/// Persist the compaction metadata, retrying every write failure in place
/// with backoff (at most `PERSIST_BACKOFF.len()` retries). Unreadable storage
/// is the common transient shape but is not distinguished. A last attempt
/// that still fails is wrapped in [`PersistFailure`] so the runner can tell
/// "summary done, storage failed" apart from a summarize failure and must not
/// rerun the LLM call.
async fn persist_summary<E>(
    store: &Arc<dyn Store>,
    id: &str,
    patch: &SessionPatch,
    on_event: &mut E,
) -> Result<()>
where
    E: FnMut(SessionEvent) + Send + ?Sized,
{
    let budget = PERSIST_BACKOFF.len() + 1;
    let mut attempt = 0;
    loop {
        match store.update_session(id, patch).await {
            Ok(()) => return Ok(()),
            Err(error) if attempt < PERSIST_BACKOFF.len() => {
                tracing::warn!(
                    attempt = attempt + 1,
                    budget,
                    unreadable = is_unreadable_storage(&error),
                    error = %error,
                    "compaction metadata write failed; retrying the write, not the summarizer"
                );
                on_event(SessionEvent::Status(format!(
                    "compaction summary not persisted yet; retrying {}/{}",
                    attempt + 1,
                    PERSIST_BACKOFF.len()
                )));
                tokio::time::sleep(PERSIST_BACKOFF[attempt]).await;
                attempt += 1;
            }
            Err(error) => {
                return Err(anyhow::Error::new(PersistFailure { source: error })
                    .context("persist compaction metadata"));
            }
        }
    }
}

/// Compact the transcript, guarding the status line around the real work.
///
/// Thin wrapper over [`compact_inner`]: the inner run raises
/// `compacting conversation…` before the summarize call and only clears it on
/// success, so every `Err` leaving it (summarize failure, cancellation, a
/// persist failure, the harness precondition) is followed here by an empty
/// status. Without this the frontends keep rendering the stale compacting
/// status after the runner has already given up. The `nothing to compact yet`
/// notice is an `Ok(None)` outcome, so it is deliberately left in place.
pub async fn compact(
    session: &mut SessionState,
    registry: &HashMap<String, ToolArc>,
    on_event: &mut (impl FnMut(SessionEvent) + Send + ?Sized),
) -> Result<Option<String>> {
    let outcome = compact_inner(session, registry, on_event).await;
    if outcome.is_err() {
        on_event(SessionEvent::Status(String::new()));
    }
    outcome
}

/// The compaction pipeline: split the transcript, summarize the head with the
/// LLM, replace it with the synthetic summary message and persist the summary
/// metadata. Emits progress statuses through `on_event`; the caller
/// ([`compact`]) owns clearing the status on failure.
async fn compact_inner(
    session: &mut SessionState,
    _registry: &HashMap<String, ToolArc>,
    on_event: &mut (impl FnMut(SessionEvent) + Send + ?Sized),
) -> Result<Option<String>> {
    anyhow::ensure!(
        session.harness.harness != opencoder_core::harness::Harness::Codex,
        "Codex manages its own context; OpenCoder compaction is unavailable for this harness"
    );
    let tail = session.config.compaction.tail_turns as usize;
    let Some(split) = compaction_split(&session.messages, tail) else {
        // Genuinely nothing to summarize (empty or single-message transcript).
        on_event(SessionEvent::Status("nothing to compact yet".into()));
        return Ok(None);
    };
    on_event(SessionEvent::Status("compacting conversation…".into()));
    let head: Vec<Message> = session.messages[..split].to_vec();

    // If a previous compaction summary exists in the head, extract its text so
    // the summarizer can incrementally update it rather than starting fresh.
    let previous_summary: Option<String> = head
        .iter()
        .find(|m| m.synthetic && m.role == Role::User && m.text().starts_with(SUMMARY_PREFIX))
        .map(|m| {
            let text = m.text();
            text.strip_prefix(SUMMARY_PREFIX)
                .and_then(|t| t.strip_prefix('\n'))
                .unwrap_or(&text)
                .to_string()
        });

    // Strip image content from the summarization input: the (possibly
    // non-vision) small_model cannot consume `image_url` parts, and the head
    // images are preserved separately on the summary message below rather than
    // described in prose. Text/tool content is unchanged.
    let head_for_summary = strip_images(&head);
    let summary = summarize(
        &head_for_summary,
        session,
        previous_summary.as_deref(),
        on_event,
    )
    .await?;
    let mut summary_msg = compaction_message(summary.clone());
    // Preserve recent images from the discarded head by attaching them to the
    // summary message. They then travel with the summary as legal `image_url`
    // parts in the (vision-capable) main model's context. Keeping them on the
    // single summary message (instead of a separate synthetic turn) leaves the
    // `summary_seq` accounting unchanged: the summary is still exactly one
    // in-memory-only message.
    let preserved = collect_head_images(&head);
    if !preserved.is_empty() {
        for url in &preserved {
            summary_msg.blocks.push(ContentBlock::Image {
                url: url.clone(),
                detail: None,
            });
        }
    }
    let tail_msgs: Vec<Message> = session.messages[split..].to_vec();
    session.messages = vec![summary_msg].into_iter().chain(tail_msgs).collect();

    // Persist compaction summary to the store so resume can reconstruct
    // the compacted transcript instead of reloading the full history.
    //
    // Compute the new skip BEFORE calling after_compaction (which clears
    // handoff_seq). Bookkeeping is updated BEFORE the DB write so the in-memory
    // state stays coherent even if persistence fails — the error is propagated
    // so the caller (run_loop) can surface it. Every write failure gets a
    // bounded in-place retry (see `persist_summary`); a persist failure is
    // tagged so the runner does not rerun the summarize LLM call.
    let prev_skip = session.summary_seq.or(session.handoff_seq).unwrap_or(0);
    let head_store_msgs = if prev_skip > 0 || session.handoff_seq.is_some() {
        split.saturating_sub(1)
    } else {
        split
    };
    let new_skip = prev_skip + head_store_msgs as i64;
    session.after_compaction(summary.clone(), new_skip);
    session.summary_images = preserved.clone();
    if let Some(store) = &session.store {
        let patch = SessionPatch {
            summary: Some(summary.clone()),
            summary_seq: Some(new_skip),
            // Persist the head images that survived compaction so resume
            // can rebuild the summary message WITHOUT reloading the
            // soft-deleted compacted head (the fix for long-session
            // resume stalls).
            summary_images: Some(preserved.clone()),
            updated_at: Some(now_ms()),
            clear_handoff: true,
            ..Default::default()
        };
        persist_summary(store, &session.id, &patch, on_event).await?;
    }

    // Success-path clear. Every `?` above bypasses this line; the matching
    // failure clear lives in the `compact` wrapper, which observes them all.
    on_event(SessionEvent::Status(String::new()));
    Ok(Some(summary))
}

/// Indices that delimit summarizable conversation turns (used by both the
/// ideal-turn split and the over-budget fallback).
///
/// A message is a turn start when it is:
///   - the first message (index 0), or
///   - a real (non-synthetic) user message, or
///   - an assistant message that follows a tool message (the model's fresh
///     response after consuming tool results — a new cycle within a single
///     user request, common in tool-intensive coding sessions).
///
/// This generalization ensures compaction fires for single-user tasks that
/// accumulate many tool roundtrips — the most common coding-agent shape —
/// without changing the split point for classic multi-user sessions (where
/// every turn start is already a real user message, so the set is identical).
fn turn_start_indices(messages: &[Message]) -> Vec<usize> {
    messages
        .iter()
        .enumerate()
        .filter(|(i, m)| {
            *i == 0
                || (m.role == Role::User && !m.synthetic)
                || (m.role == Role::Assistant && *i > 0 && messages[i - 1].role == Role::Tool)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Ideal split point: keep `tail_turns` recent turns as the tail. Returns 0
/// when there are too few turns to split while preserving any tail — the
/// caller (`compact`) applies a progress-guaranteeing fallback via
/// `compaction_split` in that case. `tail_turns == 0` keeps no tail at all:
/// the ideal split summarizes the entire transcript.
#[cfg_attr(not(test), allow(dead_code))]
fn split_index(messages: &[Message], tail_turns: usize) -> usize {
    // `tail_turns == 0`: nothing is retained, so the whole transcript is the
    // summarizable head.
    if tail_turns == 0 {
        return messages.len();
    }
    let turn_starts = turn_start_indices(messages);
    if turn_starts.len() <= tail_turns {
        return 0;
    }
    turn_starts[turn_starts.len() - tail_turns]
}

/// Resolve the head/tail split for compaction. Unlike `split_index` (the
/// *ideal* turn-aware split, which returns 0 when there are too few turns),
/// this guarantees forward progress when the transcript is over budget:
/// instead of bailing out it falls back to summarizing the oldest turn (or,
/// for a single conversation turn, everything except the most recent message),
/// so an oversized short-turn conversation is still compressed rather than
/// shipped to the model verbatim. `tail_turns == 0` skips the fallbacks and
/// the boundary search entirely: nothing is retained, everything is summarized.
///
/// Returns `None` only when there is genuinely nothing to summarize — an
/// empty transcript or a single message.
fn compaction_split(messages: &[Message], tail_turns: usize) -> Option<usize> {
    let desired = preferred_split(messages, tail_turns)?;
    // An empty retained tail trivially satisfies the tool_use/tool_result
    // pairing constraint: every pair (answered or not) rides the summarized
    // head together, so no boundary backtrack is needed.
    if desired >= messages.len() {
        return Some(desired);
    }
    boundary::tool_safe_split(messages, desired)
}

mod boundary;

fn preferred_split(messages: &[Message], tail_turns: usize) -> Option<usize> {
    // `tail_turns == 0`: retain nothing — the whole transcript is summarized
    // into the summary message. A single-message (or empty) transcript still
    // has nothing to compact.
    if tail_turns == 0 {
        return (messages.len() >= 2).then_some(messages.len());
    }
    let turn_starts = turn_start_indices(messages);
    if turn_starts.is_empty() {
        return None;
    }
    // Ideal: keep `tail_turns` recent turns as the tail.
    if turn_starts.len() > tail_turns {
        return Some(turn_starts[turn_starts.len() - tail_turns]);
    }
    // Fewer turns than tail_turns, but we are over budget (the caller only
    // invokes compaction when `should_compact` fired). Summarize the oldest
    // turn and keep every subsequent turn as the tail.
    if turn_starts.len() >= 2 {
        return Some(turn_starts[1]);
    }
    // A single conversation turn. Keep the most recent message intact and
    // summarize whatever precedes it (if anything).
    (messages.len() > 1).then_some(1)
}

async fn summarize(
    head: &[Message],
    session: &SessionState,
    previous_summary: Option<&str>,
    on_event: &mut (impl FnMut(SessionEvent) + Send + ?Sized),
) -> Result<String> {
    let mut msgs: Vec<Message> = Vec::new();
    // System prompt: anchored context summarization assistant.
    msgs.push(Message::system(
        "compaction-system",
        compaction_system_prompt(),
    ));
    // The conversation head to summarize.
    msgs.extend_from_slice(head);
    // User prompt: structured output template (+ optional previous-summary).
    msgs.push(Message::user(
        "compaction-user",
        compaction_user_prompt(previous_summary),
    ));
    // Summarization is a cheap background call → use small_model when configured.
    let model = session
        .config
        .small_model
        .as_deref()
        .unwrap_or(&session.config.model)
        .to_string();
    let req = ChatRequest {
        purpose: opencoder_llm::RequestPurpose::Compaction,
        model,
        messages: msgs,
        tools: Vec::new(),
        tool_choice: None,
        // No pinned temperature: the provider default is the only value
        // guaranteed valid for every model (some only accept one fixed
        // temperature); a provider pin in config still overrides this.
        temperature: None,
        max_tokens: session.config.compaction.buffer,
        reasoning_effort: None,
        cache_salt: crate::cache_salt_for(session),
    };
    let mut rx = session.client.chat_stream(req)?;
    let mut text = String::new();
    let mut completed = false;
    // Cancel guard only: the event-level idle watchdog now lives inside the
    // streaming client, which retries stalls transparently. A double-Esc / web
    // interrupt during the compaction-summary stream must still break out
    // promptly instead of blocking the runner. On cancel we abandon the
    // summary -- `compact` only rewrites `session.messages` AFTER this returns
    // Ok, so abandoning leaves the transcript untouched.
    let mut cancel_fut = std::pin::pin!(await_cancel(session));
    loop {
        tokio::select! {
            biased;
            _ = &mut cancel_fut => {
                on_event(SessionEvent::Status("interrupted".into()));
                return Err(anyhow!("cancelled"));
            }
            ev = rx.recv() => {
                let ev = match ev { Some(ev) => ev, None => break };
                match ev {
                    LlmEvent::TextDelta(t) => {
                        text.push_str(&t);
                        on_event(SessionEvent::CompactionDelta(t));
                    }
                    LlmEvent::Completed { text: t, .. } => {
                completed = true;
                        text = t;
                    }
                    LlmEvent::Retrying { .. } => {
                        // Mid-stream retry: the client discarded its partial
                        // summary and regenerates from scratch. Drop deltas
                        // accumulated so far so the two attempts aren't
                        // concatenated; the final `Completed` overwrites `text`.
                        text.clear();
                    }
                    LlmEvent::Error(e) => return Err(anyhow!(e)),
                    _ => {}
                }
            }
        }
    }
    if !completed {
        return Err(anyhow::anyhow!("stream ended without completion"));
    }
    if text.trim().is_empty() {
        return Err(anyhow!("empty compaction summary"));
    }
    Ok(text)
}

/// Maximum number of images preserved from a compacted or handed-off head.
/// Keeping a bounded recent set avoids unbounded context growth while ensuring
/// key visual context survives summarization. `estimate_chars` already bills
/// ~256 tokens per image, so this caps the added cost near ~1k tokens.
const MAX_PRESERVED_IMAGES: usize = 4;

/// Collect image URIs from messages that are about to be discarded by
/// compaction or a transcript handoff -- both user-attached `Image` blocks and
/// tool-returned `ToolResult.images`. Keeps the most recent
/// `MAX_PRESERVED_IMAGES` (newest last) so the freshest visual context
/// survives while older ones are summarized in prose.
pub(crate) fn collect_head_images(head: &[Message]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for m in head {
        for b in &m.blocks {
            match b {
                ContentBlock::Image { url, .. } => all.push(url.clone()),
                ContentBlock::ToolResult { images, .. } => {
                    all.extend(images.iter().cloned());
                }
                _ => {}
            }
        }
    }
    if all.len() > MAX_PRESERVED_IMAGES {
        all.split_off(all.len() - MAX_PRESERVED_IMAGES)
    } else {
        all
    }
}

/// Strip all image content from a message slice -- both `Image` blocks and the
/// `images` vec on `ToolResult` -- returning clones safe to send to a possibly
/// non-vision summarizer model. Text and tool content is left unchanged so the
/// summary still reflects what was said.
fn strip_images(messages: &[Message]) -> Vec<Message> {
    messages
        .iter()
        .map(|m| {
            let mut stripped = m.clone();
            stripped
                .blocks
                .retain(|b| !matches!(b, ContentBlock::Image { .. }));
            for b in &mut stripped.blocks {
                if let ContentBlock::ToolResult { images, .. } = b {
                    images.clear();
                }
            }
            stripped
        })
        .collect()
}

pub(crate) fn compaction_message(summary: String) -> Message {
    let mut m = Message::user(
        crate::runner::new_id(),
        format!("{SUMMARY_PREFIX}\n{summary}"),
    );
    m.synthetic = true;
    m
}

#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod tests;

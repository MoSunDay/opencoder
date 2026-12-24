use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use opencoder_core::Message;

use opencoder_store::EventKind;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SessionEvent {
    /// One provider/model round started. This is display-only lifecycle data:
    /// it never enters [`Message`] content or the next model request context.
    LlmRoundStart {
        started_at_ms: i64,
    },
    /// The current provider/model round finished, including every tool call
    /// requested by its assistant message.
    LlmRoundEnd,
    /// Discard only the current uncommitted attempt before a stream retry.
    LlmAttemptReset,
    /// Real token usage of one completed provider round, emitted right after
    /// the assistant message (with its `usage`) is persisted. Carries the
    /// provider-reported `total_tokens` (input+output, incl. cache) so display
    /// surfaces can accumulate a session-lifetime cost without re-reading
    /// messages. The split `input_tokens`/`output_tokens` let the TUI show the
    /// provider-truth context size of the latest round. Parent views fold
    /// subagent rounds into their lifetime cost too (the runner forwards each
    /// child round as `SubagentChild(LlmUsage)`). Emitted only when the
    /// provider returned usage; rounds without usage simply contribute
    /// nothing. Old persisted payloads predate the split fields and
    /// deserialize them to `0` (`#[serde(default)]`).
    LlmUsage {
        total_tokens: u64,
        #[serde(default)]
        input_tokens: u64,
        #[serde(default)]
        output_tokens: u64,
    },
    TextDelta(String),
    ReasoningDelta(String),
    ToolStart {
        id: String,
        name: String,
        input: Value,
    },
    ToolEnd {
        id: String,
        name: String,
        output: String,
        is_error: bool,
        /// Image attachments returned by a tool (data URIs or URLs), rendered
        /// inline in the TUI transcript alongside the text output. Defaults to
        /// empty when absent (backward-compatible with old persisted events).
        #[serde(default)]
        images: Vec<String>,
    },
    AgentSwitch(String),
    /// The active model was switched at runtime (e.g. via the `/model` menu
    /// or the web `POST /sessions/:id/model` endpoint). Carries the new
    /// `"provider/model_id"` string so display surfaces and resume stay in
    /// sync with the on-disk config.
    ModelSwitch(String),
    /// A session-only Act/Plan model picked while a turn was running was
    /// applied right after an LLM round completed: the request that just
    /// finished used the previous model, every later request uses `model`.
    /// `mode` is the `act`/`plan` wire key of the pick; `error` is set when it
    /// could not be persisted, in which case the runtime stays on the previous
    /// model. Display-only lifecycle data like the sidecar frames: the durable
    /// truth is the session model metadata, so it is never persisted.
    ModelOverrideApplied {
        mode: String,
        model: String,
        #[serde(default)]
        error: Option<String>,
    },
    /// A config reload a frontend queued while a turn was running was applied
    /// right after an LLM round completed: the request that just finished
    /// used the previous config, every later request uses the new one (its
    /// effective model change, if any, is announced by the preceding
    /// `ModelSwitch`). `error` is set when the durable Shared base could not
    /// be persisted, in which case the runtime stays on the previous config.
    /// Display-only lifecycle data like the sidecar frames: the durable
    /// truth is the config file plus the session row, so it is never persisted.
    ConfigReloadApplied {
        #[serde(default)]
        error: Option<String>,
    },
    Compaction(String),
    CompactionDelta(String),
    Status(String),
    /// A subagent (task tool) started. `child_session_id` is the child's
    /// session for loading its transcript from the store.
    SubagentStart {
        id: String,
        kind: String,
        prompt: String,
        child_session_id: String,
    },
    /// A subagent finished. `cancelled` is set when the run was interrupted
    /// (shared cancel token) before producing a real result; the parent
    /// tool_use is left open in that case to be replayed on the next turn.
    SubagentEnd {
        id: String,
        ok: bool,
        #[serde(default)]
        cancelled: bool,
        summary: String,
    },
    /// A child event from a running subagent, tagged with the tool-call id so
    /// the TUI can route it into the subagent's foldable block.
    SubagentChild {
        id: String,
        ev: Box<SessionEvent>,
    },
    /// A session-scoped background shell (`bash`/`powershell` with
    /// `background: true`) started.
    BgShellStart {
        id: String,
        command: String,
        #[serde(default)]
        workdir: String,
        #[serde(default)]
        pid: u32,
        #[serde(default)]
        output_path: String,
        #[serde(default)]
        started_at_ms: i64,
    },
    /// A session-scoped background shell reached a terminal state.
    BgShellEnd {
        id: String,
        ok: bool,
        #[serde(default)]
        cancelled: bool,
        #[serde(default)]
        exit_code: Option<i32>,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        completed_at_ms: i64,
    },
    /// A sidecar loop answered its first question: the temporary observer
    /// session (`sidecar-<ulid>`) was created from a snapshot of the main
    /// session's context and the question was handed to it. Display-only
    /// lifecycle frame — never persisted (see [`SessionEvent::is_sidecar_frame`]).
    SidecarStart {
        id: String,
        question: String,
    },
    /// A content frame from a running sidecar, tagged with the sidecar id so
    /// the TUI can route it into the sidecar's foldable view. Like
    /// `SubagentChild`, but the payload is **never** persisted: sidecar
    /// content stays in memory, and its token cost reaches the durable layer
    /// through the tagged [`SessionEvent::SidecarUsage`] frames instead.
    SidecarChild {
        id: String,
        ev: Box<SessionEvent>,
    },
    /// One sidecar question finished. `rounds` is the number of LLM rounds
    /// the sidecar ran for this question and `total_tokens` the usage it
    /// consumed (already accounted to the main task via the
    /// [`SessionEvent::SidecarUsage`] frames). `answer` is the final
    /// assistant text (empty on failure). Display-only — never persisted.
    SidecarTurn {
        id: String,
        ok: bool,
        answer: String,
        elapsed_ms: u64,
        total_tokens: u64,
        rounds: usize,
    },
    /// Real token usage of one completed sidecar LLM round — the sidecar's
    /// cost-accounting channel to the main task. Tagged with the sidecar id
    /// so a parent view can tell it apart from its OWN
    /// [`SessionEvent::LlmUsage`]: the spend folds into the session-lifetime
    /// cost, but it must never be taken as the parent's latest-round context
    /// size (the child runs on a borrowed snapshot in its own window;
    /// nothing it sees belongs to the parent's next request). Unlike the
    /// three `Sidecar*` content frames this variant is **persistable** — it
    /// is deliberately not covered by [`SessionEvent::is_sidecar_frame`] —
    /// and keeps its own `sidecar_usage` SSE kind so a replaying client can
    /// apply the same cost-only rule. Old payloads predate the split fields
    /// and deserialize them to `0` (`#[serde(default)]`).
    SidecarUsage {
        id: String,
        total_tokens: u64,
        #[serde(default)]
        input_tokens: u64,
        #[serde(default)]
        output_tokens: u64,
    },
    /// Emitted after compaction rewrites the transcript. Carries the new
    /// message list so display surfaces can rebuild their view.
    TranscriptReset(Vec<Message>),
    /// A queued follow-up was consumed (drained) at an idle boundary. Carries
    /// the consumed input's row seq so the TUI can drop it from its pending
    /// mirror instead of leaving a stale `[queued]` row until `Done`.
    QueueConsumed {
        seq: i64,
        /// The model-facing echo text so display surfaces can echo it at the
        /// exact activation instant — without this, stateless clients (web /
        /// CLI) cannot show the text until the turn finishes and `/messages`
        /// is re-fetched. Carries only what entered context: a compound
        /// control command's tail; a bare command echoes nothing (empty
        /// text). Defaults to empty for old persisted events.
        #[serde(default)]
        text: String,
    },
    /// A steered input was consumed (promoted) at a turn boundary. Carries
    /// the consumed input's row seq so the TUI can drop it from its pending
    /// mirror instead of leaving a stale `steer` row until `Done`.
    SteerConsumed {
        seq: i64,
        /// The promoted steer prompt's model-facing echo text, same rationale
        /// as `QueueConsumed` (compound tail only; bare commands stay empty).
        #[serde(default)]
        text: String,
    },
    Done,
    Error(String),
}

impl SessionEvent {
    /// The granular SSE event-name string for this variant.
    /// Single source of truth shared by the web layer (live broadcast +
    /// replay) and the TUI (persistence), so a session driven by either
    /// surface replays identically.
    pub fn sse_kind(&self) -> &'static str {
        match self {
            SessionEvent::LlmRoundStart { .. } => "llm_round_start",
            SessionEvent::LlmRoundEnd => "llm_round_end",
            SessionEvent::LlmAttemptReset => "llm_attempt_reset",
            SessionEvent::LlmUsage { .. } => "llm_usage",
            SessionEvent::TextDelta(_) => "text_delta",
            SessionEvent::ReasoningDelta(_) => "reasoning_delta",
            SessionEvent::ToolStart { .. } => "tool_start",
            SessionEvent::ToolEnd { .. } => "tool_end",
            SessionEvent::AgentSwitch(_) => "agent_switched",
            SessionEvent::ModelSwitch(_) => "model_switched",
            SessionEvent::ModelOverrideApplied { .. } => "model_override_applied",
            SessionEvent::ConfigReloadApplied { .. } => "config_reload_applied",
            SessionEvent::Compaction(_) => "compaction",
            SessionEvent::CompactionDelta(_) => "compaction_delta",
            SessionEvent::Status(_) => "status",
            SessionEvent::Done => "done",
            SessionEvent::Error(_) => "error",
            SessionEvent::SubagentStart { .. } => "subagent_start",
            SessionEvent::SubagentEnd { .. } => "subagent_end",
            SessionEvent::SubagentChild { .. } => "subagent_child",
            SessionEvent::BgShellStart { .. } => "bg_shell_start",
            SessionEvent::BgShellEnd { .. } => "bg_shell_end",
            SessionEvent::SidecarStart { .. } => "sidecar_start",
            SessionEvent::SidecarChild { .. } => "sidecar_child",
            SessionEvent::SidecarTurn { .. } => "sidecar_turn",
            SessionEvent::SidecarUsage { .. } => "sidecar_usage",
            SessionEvent::TranscriptReset(_) => "transcript_reset",
            SessionEvent::QueueConsumed { .. } => "queue_consumed",
            SessionEvent::SteerConsumed { .. } => "steer_consumed",
        }
    }

    /// The structured JSON payload for this variant, matching the SSE wire
    /// format. Both web and TUI use this for persistence so the replayed
    /// payload shape is identical to the live broadcast.
    pub fn sse_data(&self) -> serde_json::Value {
        match self {
            SessionEvent::LlmRoundStart { started_at_ms } => {
                serde_json::json!({ "started_at_ms": started_at_ms })
            }
            SessionEvent::LlmRoundEnd | SessionEvent::LlmAttemptReset => serde_json::json!({}),
            SessionEvent::LlmUsage {
                total_tokens,
                input_tokens,
                output_tokens,
            } => serde_json::json!({
                "total_tokens": total_tokens,
                "input_tokens": input_tokens,
                "output_tokens": output_tokens
            }),
            SessionEvent::TextDelta(t) => serde_json::json!({ "text": t }),
            SessionEvent::ReasoningDelta(r) => serde_json::json!({ "text": r }),
            SessionEvent::ToolStart { id, name, input } => {
                serde_json::json!({ "id": id, "name": name, "input": input })
            }
            SessionEvent::ToolEnd {
                id,
                name,
                output,
                is_error,
                images,
            } => {
                serde_json::json!({ "id": id, "name": name, "output": output, "is_error": is_error, "images": images })
            }
            SessionEvent::AgentSwitch(a) => serde_json::json!({ "agent": a }),
            SessionEvent::ModelSwitch(m) => serde_json::json!({ "model": m }),
            SessionEvent::ModelOverrideApplied { mode, model, error } => {
                serde_json::json!({ "mode": mode, "model": model, "error": error })
            }
            SessionEvent::ConfigReloadApplied { error } => {
                serde_json::json!({ "error": error })
            }
            SessionEvent::Compaction(s) => serde_json::json!({ "summary": s }),
            SessionEvent::CompactionDelta(t) => serde_json::json!({ "text": t }),
            SessionEvent::Status(s) => serde_json::json!({ "status": s }),
            SessionEvent::Done => serde_json::json!({}),
            SessionEvent::Error(e) => serde_json::json!({ "error": e }),
            SessionEvent::SubagentStart {
                id,
                kind,
                prompt,
                child_session_id,
            } => {
                serde_json::json!({ "id": id, "kind": kind, "prompt": prompt, "child_session_id": child_session_id })
            }
            SessionEvent::SubagentEnd {
                id,
                ok,
                cancelled,
                summary,
            } => {
                serde_json::json!({ "id": id, "ok": ok, "cancelled": cancelled, "summary": summary })
            }
            SessionEvent::SubagentChild { id, ev } => {
                serde_json::json!({ "id": id, "event": ev })
            }
            SessionEvent::BgShellStart {
                id,
                command,
                workdir,
                pid,
                output_path,
                started_at_ms,
            } => serde_json::json!({
                "id": id,
                "command": command,
                "workdir": workdir,
                "pid": pid,
                "output_path": output_path,
                "started_at_ms": started_at_ms,
            }),
            SessionEvent::BgShellEnd {
                id,
                ok,
                cancelled,
                exit_code,
                summary,
                completed_at_ms,
            } => serde_json::json!({
                "id": id,
                "ok": ok,
                "cancelled": cancelled,
                "exit_code": exit_code,
                "summary": summary,
                "completed_at_ms": completed_at_ms,
            }),
            SessionEvent::SidecarStart { id, question } => {
                serde_json::json!({ "id": id, "question": question })
            }
            SessionEvent::SidecarChild { id, ev } => {
                serde_json::json!({ "id": id, "event": ev })
            }
            SessionEvent::SidecarTurn {
                id,
                ok,
                answer,
                elapsed_ms,
                total_tokens,
                rounds,
            } => serde_json::json!({
                "id": id, "ok": ok, "answer": answer, "elapsed_ms": elapsed_ms,
                "total_tokens": total_tokens, "rounds": rounds
            }),
            SessionEvent::SidecarUsage {
                id,
                total_tokens,
                input_tokens,
                output_tokens,
            } => serde_json::json!({
                "id": id, "total_tokens": total_tokens,
                "input_tokens": input_tokens, "output_tokens": output_tokens
            }),
            SessionEvent::TranscriptReset(_) => serde_json::json!({}),
            SessionEvent::QueueConsumed { seq, text } => {
                serde_json::json!({ "seq": seq, "text": text })
            }
            SessionEvent::SteerConsumed { seq, text } => {
                serde_json::json!({ "seq": seq, "text": text })
            }
        }
    }

    /// Reconstruct a `SessionEvent` from an SSE event-name (`sse_kind`) and its
    /// payload (`sse_data`). This is the inverse of `sse_kind()` + `sse_data()`,
    /// letting a remote client (`opencoder client`) rebuild the structured event
    /// stream from a server's `/events` SSE wire format.
    ///
    /// Returns `None` for an unrecognized `kind`. `TranscriptReset` carries no
    /// messages on the wire (its payload is `{}`), so it is returned as an empty
    /// marker — callers that need the rebuilt transcript must re-fetch
    /// `/messages`. `SubagentChild` deserializes its nested `event` as the enum
    /// (not the SSE form), matching how `sse_data` serializes it.
    pub fn from_sse(kind: &str, data: serde_json::Value) -> Option<Self> {
        Some(match kind {
            "llm_round_start" => SessionEvent::LlmRoundStart {
                started_at_ms: data.get("started_at_ms")?.as_i64()?,
            },
            "llm_round_end" => SessionEvent::LlmRoundEnd,
            "llm_attempt_reset" => SessionEvent::LlmAttemptReset,
            "llm_usage" => SessionEvent::LlmUsage {
                total_tokens: data.get("total_tokens")?.as_u64()?,
                // Old payloads carry only total_tokens; the split defaults to 0.
                input_tokens: data
                    .get("input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default(),
                output_tokens: data
                    .get("output_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default(),
            },
            "text_delta" => SessionEvent::TextDelta(data.get("text")?.as_str()?.to_string()),
            "reasoning_delta" => {
                SessionEvent::ReasoningDelta(data.get("text")?.as_str()?.to_string())
            }
            "tool_start" => SessionEvent::ToolStart {
                id: data.get("id")?.as_str()?.to_string(),
                name: data.get("name")?.as_str()?.to_string(),
                input: data.get("input")?.clone(),
            },
            "tool_end" => SessionEvent::ToolEnd {
                id: data.get("id")?.as_str()?.to_string(),
                name: data.get("name")?.as_str()?.to_string(),
                output: data.get("output")?.as_str()?.to_string(),
                is_error: data.get("is_error")?.as_bool().unwrap_or(false),
                images: data
                    .get("images")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
            },
            "agent_switched" => SessionEvent::AgentSwitch(data.get("agent")?.as_str()?.to_string()),
            "model_switched" => SessionEvent::ModelSwitch(data.get("model")?.as_str()?.to_string()),
            "model_override_applied" => SessionEvent::ModelOverrideApplied {
                mode: data.get("mode")?.as_str()?.to_string(),
                model: data.get("model")?.as_str()?.to_string(),
                error: data
                    .get("error")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
            },
            "config_reload_applied" => SessionEvent::ConfigReloadApplied {
                error: data
                    .get("error")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
            },
            "compaction" => SessionEvent::Compaction(data.get("summary")?.as_str()?.to_string()),
            "compaction_delta" => {
                SessionEvent::CompactionDelta(data.get("text")?.as_str()?.to_string())
            }
            "status" => SessionEvent::Status(data.get("status")?.as_str()?.to_string()),
            "subagent_start" => SessionEvent::SubagentStart {
                id: data.get("id")?.as_str()?.to_string(),
                kind: data.get("kind")?.as_str()?.to_string(),
                prompt: data.get("prompt")?.as_str()?.to_string(),
                child_session_id: data.get("child_session_id")?.as_str()?.to_string(),
            },
            "subagent_end" => SessionEvent::SubagentEnd {
                id: data.get("id")?.as_str()?.to_string(),
                ok: data.get("ok")?.as_bool().unwrap_or(false),
                cancelled: data.get("cancelled")?.as_bool().unwrap_or(false),
                summary: data.get("summary")?.as_str()?.to_string(),
            },
            "subagent_child" => {
                let ev: SessionEvent = serde_json::from_value(data.get("event")?.clone()).ok()?;
                SessionEvent::SubagentChild {
                    id: data.get("id")?.as_str()?.to_string(),
                    ev: Box::new(ev),
                }
            }
            "bg_shell_start" => SessionEvent::BgShellStart {
                id: data.get("id")?.as_str()?.to_string(),
                command: data.get("command")?.as_str()?.to_string(),
                workdir: data
                    .get("workdir")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                pid: data
                    .get("pid")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(0),
                output_path: data
                    .get("output_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                started_at_ms: data
                    .get("started_at_ms")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
            },
            "bg_shell_end" => SessionEvent::BgShellEnd {
                id: data.get("id")?.as_str()?.to_string(),
                ok: data.get("ok")?.as_bool()?,
                cancelled: data
                    .get("cancelled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                exit_code: data
                    .get("exit_code")
                    .and_then(|v| v.as_i64())
                    .and_then(|n| i32::try_from(n).ok()),
                summary: data
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                completed_at_ms: data
                    .get("completed_at_ms")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
            },
            "sidecar_start" => SessionEvent::SidecarStart {
                id: data.get("id")?.as_str()?.to_string(),
                question: data.get("question")?.as_str()?.to_string(),
            },
            "sidecar_child" => {
                let ev: SessionEvent = serde_json::from_value(data.get("event")?.clone()).ok()?;
                SessionEvent::SidecarChild {
                    id: data.get("id")?.as_str()?.to_string(),
                    ev: Box::new(ev),
                }
            }
            "sidecar_turn" => SessionEvent::SidecarTurn {
                id: data.get("id")?.as_str()?.to_string(),
                ok: data.get("ok")?.as_bool().unwrap_or(false),
                answer: data.get("answer")?.as_str()?.to_string(),
                elapsed_ms: data.get("elapsed_ms")?.as_u64().unwrap_or(0),
                total_tokens: data.get("total_tokens")?.as_u64().unwrap_or(0),
                rounds: data.get("rounds").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
            },
            "sidecar_usage" => SessionEvent::SidecarUsage {
                id: data.get("id")?.as_str()?.to_string(),
                total_tokens: data.get("total_tokens")?.as_u64()?,
                // Cost-only payloads only need the total; the split defaults to 0.
                input_tokens: data
                    .get("input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default(),
                output_tokens: data
                    .get("output_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_default(),
            },
            "transcript_reset" => {
                // Wire payload is `{}`; the rebuilt message list is intentionally
                // empty (see method doc). Callers re-fetch /messages if needed.
                SessionEvent::TranscriptReset(Vec::new())
            }
            "queue_consumed" => SessionEvent::QueueConsumed {
                seq: data.get("seq")?.as_i64()?,
                text: data
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            },
            "steer_consumed" => SessionEvent::SteerConsumed {
                seq: data.get("seq")?.as_i64()?,
                text: data
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            },
            "done" => SessionEvent::Done,
            "error" => SessionEvent::Error(data.get("error")?.as_str()?.to_string()),
            _ => return None,
        })
    }

    /// Coarse [`EventKind`] for backward-compatible DB `type` column.
    pub fn coarse_kind(&self) -> EventKind {
        match self {
            SessionEvent::LlmAttemptReset
            | SessionEvent::LlmRoundStart { .. }
            | SessionEvent::LlmRoundEnd
            | SessionEvent::LlmUsage { .. } => EventKind::Step,
            SessionEvent::TextDelta(_) => EventKind::TextDelta,
            SessionEvent::ReasoningDelta(_) => EventKind::TextDelta,
            SessionEvent::ToolStart { .. } => EventKind::ToolStart,
            SessionEvent::ToolEnd { .. } => EventKind::ToolEnd,
            SessionEvent::AgentSwitch(_) => EventKind::AgentSwitched,
            SessionEvent::ModelSwitch(_) => EventKind::ModelSwitched,
            SessionEvent::ModelOverrideApplied { .. }
            | SessionEvent::ConfigReloadApplied { .. } => EventKind::Step,
            SessionEvent::Compaction(_) => EventKind::Compaction,
            SessionEvent::CompactionDelta(_) => EventKind::Compaction,
            SessionEvent::Status(_) => EventKind::Step,
            SessionEvent::Done => EventKind::Done,
            SessionEvent::Error(_) => EventKind::Error,
            SessionEvent::SubagentStart { .. }
            | SessionEvent::SubagentEnd { .. }
            | SessionEvent::SubagentChild { .. }
            | SessionEvent::BgShellStart { .. }
            | SessionEvent::BgShellEnd { .. }
            | SessionEvent::SidecarStart { .. }
            | SessionEvent::SidecarChild { .. }
            | SessionEvent::SidecarTurn { .. }
            | SessionEvent::SidecarUsage { .. }
            | SessionEvent::QueueConsumed { .. }
            | SessionEvent::SteerConsumed { .. } => EventKind::Step,
            SessionEvent::TranscriptReset(_) => EventKind::Compaction,
        }
    }

    /// Sidecar content frames: display-only, **never persisted**. The
    /// persistence gate (`EventSink::push`) drops them at the door, while
    /// each sidecar LLM round is still accounted to the main task through
    /// the persistable `SidecarUsage` frame (deliberately NOT matched here).
    /// Keeping this predicate in one place lets every future persistence
    /// surface (session sink, TUI mirror) derive the same rule instead of
    /// re-deriving it per site.
    pub fn is_sidecar_frame(&self) -> bool {
        matches!(
            self,
            SessionEvent::SidecarStart { .. }
                | SessionEvent::SidecarChild { .. }
                | SessionEvent::SidecarTurn { .. }
        )
    }

    /// Display-only frames that **no persistence surface may record**: the
    /// sidecar content frames plus the mid-turn model pick and config reload
    /// notifications, whose durable truth (session model metadata, config
    /// file) is written by the same runner step. Every persistence gate
    /// (`EventSink::push`, TUI mirror, container event collectors) derives its
    /// rule from this predicate.
    pub fn is_ephemeral_frame(&self) -> bool {
        self.is_sidecar_frame()
            || matches!(
                self,
                SessionEvent::ModelOverrideApplied { .. }
                    | SessionEvent::ConfigReloadApplied { .. }
            )
    }
}

pub(super) const MAX_OUTPUT: usize = 4096;
pub(super) const DOOM_THRESHOLD: usize = 30;

/// Shared event sink for concurrent tool dispatch. Wraps the borrowed `FnMut`
/// closure in a `Mutex` so multiple in-flight tool/subagent futures can emit
/// events safely (emissions serialize; each is a fast push). The lifetime is
/// bound to the caller's closure — no `'static` requirement, so test closures
/// that borrow local state keep working unmodified.
pub(super) type Sink<'a> = Arc<Mutex<&'a mut (dyn FnMut(SessionEvent) + Send)>>;

#[cfg(test)]
#[path = "event/tests.rs"]
mod from_sse_tests;

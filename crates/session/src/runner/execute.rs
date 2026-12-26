use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use opencoder_core::{ToolArc, ToolContext, ToolOutput};
use opencoder_llm::tool_call::CompletedToolCall;
use tokio::sync::mpsc;

use crate::SessionState;

use super::bg::{BackgroundDone, BackgroundHub, BackgroundKind, ChannelSink, Incoming};
use super::event::{Sink, MAX_OUTPUT};
use super::steer::{await_cancel, await_turn_cancel};
use super::subagent::{boxed_subagent_body, prepare_launch, SubagentLaunch};
use super::supervise::{force_cancel_subagent, supervise, SuperviseCtx};

/// Safety-net timeout for a single leaf-tool execution. Prevents a hung tool
/// (e.g. an ssh_pty tmux call that never returns, or a hung tool whose future
/// never resolves) from freezing the
/// run loop forever. Generous enough that legitimate long-running tools are
/// unaffected. `bash` is exempt entirely: it passes `None` and relies on its
/// own internal foreground timeout (`tools::bash::BASH_TIMEOUT_SECS`): when
/// exceeded the command is moved to the background rather than killed, so the
/// two deadlines never race. The `task` subagent early-returns before this guard
/// is reached (a child session may legitimately run for many minutes).
/// Pairs with the per-read
/// LLM idle timeout (`DEFAULT_READ_TIMEOUT`); both are last-resort guards,
/// not expected to fire in normal operation.
pub(crate) const DEFAULT_TOOL_TIMEOUT: Duration = Duration::from_secs(600);

/// Extract a human-readable message from a caught panic payload
/// (`Box<dyn Any + Send>`). Panics are typically constructed from `&str` or
/// `String`; anything else degrades to a generic note.
pub(super) fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(m) = payload.downcast_ref::<&'static str>() {
        (*m).to_string()
    } else if let Some(m) = payload.downcast_ref::<String>() {
        m.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

/// Execute one tool call of the current round. A `task` call detaches only
/// on an explicit `background: true` (see [`background_requested`]); every
/// other `task` call -- flag unset included -- is awaited inline like any
/// other tool.
pub(super) async fn execute_call(
    tc: &CompletedToolCall,
    session: &SessionState,
    registry: &HashMap<String, ToolArc>,
    sink: &Sink<'_>,
) -> ToolOutput {
    let timeout = leaf_tool_timeout(&tc.name);
    execute_call_with_timeout(tc, session, registry, sink, timeout).await
}

/// Wall-clock timeout the run loop wraps a single leaf tool in. Decides the
/// safety-net fuse per tool name:
///
/// - `bash` / `question` → `None` (exempt). Bash runs its own internal deadline
///   (`tools::bash::BASH_TIMEOUT_SECS`) that hands long-running commands to the
///   background rather than killing them. Exempting it here keeps the two
///   deadlines from racing.
/// - `read` / `edit` / `search` / `view_image` → the same budget as bash
///   (`BASH_TIMEOUT_SECS`). These are local, fast tools; a hang past ~2 min is a
///   real problem. Unlike bash, on expiry they are simply cancelled with a
///   "timed out" message (the generic leaf-tool path below drops the future —
///   no background continuation, no handoff).
/// - everything else → [`DEFAULT_TOOL_TIMEOUT`] (the 10-minute net). `task`
///   early-returns before this is reached.
///
/// Pure (no state) so the routing is directly unit-testable.
pub(crate) fn leaf_tool_timeout(name: &str) -> Option<Duration> {
    match name {
        // `question` waits for a human answer: wall-clock budgeting it
        // would cut off slow users. Cancel (double-Esc / turn interrupt)
        // remains the only way out, same as bash.
        "bash" | "powershell" | "question" => None,
        "read" | "edit" | "search" | "view_image" => {
            Some(Duration::from_secs(crate::tools::bash::BASH_TIMEOUT_SECS))
        }
        _ => Some(DEFAULT_TOOL_TIMEOUT),
    }
}

/// Whether a `task` call runs detached. Harness-controlled routing: the
/// call detaches only on an explicit `background: true`; the default is the
/// inline foreground, so an unset flag, `false`, `null` or non-bool garble
/// all run inline (the call is awaited like any other tool and its result
/// is the call's tool result). The batch size never changes the routing: a
/// `task` batched with other calls stays inline and the run waits for the
/// whole batch. Pure, so the routing is unit-testable.
pub(crate) fn background_requested(input: &serde_json::Value) -> bool {
    input
        .get("background")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Like [`execute_call`] but with an injectable timeout, so the safety net is
/// unit-testable with a tiny timeout instead of waiting the full 10 minutes.
pub(super) async fn execute_call_with_timeout(
    tc: &CompletedToolCall,
    session: &SessionState,
    registry: &HashMap<String, ToolArc>,
    sink: &Sink<'_>,
    timeout: Option<Duration>,
) -> ToolOutput {
    if tc.name == "view_image" && !session.effective_config().multimodal_enabled() {
        return ToolOutput::err("view_image is disabled (`multimodal: false`)");
    }

    if tc.name == "task_result" {
        // Same gating family as `task` (defense in depth: the `subagent`
        // toggle removes it from the schemas; the read-only gate admits it
        // wherever `task` is admitted). Handled here because the readback
        // needs the SESSION's store, which `ToolContext` does not carry; the
        // registry entry is a schema-only stub.
        if !session.config.subagent_enabled() {
            return ToolOutput::err("subagent dispatch is disabled (`subagent: false`)");
        }
        if let Some(denial) = crate::bash_guard::gate_async(
            &session.agent.kind,
            &session.agent.name,
            "task_result",
            None,
            &session.working_dir,
        )
        .await
        {
            return ToolOutput::err(denial);
        }
        return crate::tools::task_result::run(session.store.as_ref(), &session.id, &tc.input)
            .await;
    }

    if tc.name == "bg" {
        if let Some(denial) = crate::bash_guard::gate_async(
            &session.agent.kind,
            &session.agent.name,
            "bg",
            None,
            &session.working_dir,
        )
        .await
        {
            return ToolOutput::err(denial);
        }
        return crate::tools::bg_tool::run(&session.id, session.store.as_ref(), &tc.input).await;
    }

    if tc.name == "task" {
        // Defense in depth: the `subagent` toggle already removes `task` from
        // the advertised schemas, but a hallucinated call must still be denied
        // here (before any child session is created).
        if !session.config.subagent_enabled() {
            return ToolOutput::err("subagent dispatch is disabled (`subagent: false`)");
        }
        // Plan admission admits `task` for evidence gathering, but the
        // sidecar kind is read-only-only by contract: gate the spawn here
        // (before any child session is created) so a sidecar cannot farm
        // mutations out to a full write-capable subagent. Same denial text
        // as the generic gate for a consistent UX.
        if let Some(denial) = crate::bash_guard::gate_async(
            &session.agent.kind,
            &session.agent.name,
            "task",
            None,
            &session.working_dir,
        )
        .await
        {
            return ToolOutput::err(denial);
        }
        // The subagent runs as a child session and may legitimately take many
        // minutes, so it is exempt from the leaf-tool `DEFAULT_TOOL_TIMEOUT`.
        // It still gets its own (generous) deadline + the cancel guard so a
        // wedged child cannot freeze the run loop forever, and an interrupt is
        // honored promptly. Early-returns: the `task` tool never reaches the
        // generic registry-dispatch path below.
        //
        // Three steps: validate the input and snapshot the launch inputs
        // (sync, no child session yet), build the child future from that
        // snapshot, then hand both to `supervise` -- the two-phase select
        // (signal race, then grace drain + force-cancel fallback) lives
        // there, decoupled from `SessionState`.
        let call_id = tc.id.clone();
        let launch = match prepare_launch(tc.input.clone(), &call_id, session).await {
            Ok(l) => l,
            Err(o) => return o,
        };
        // Activity channel: every event the child produces (tool calls, LLM
        // text/reasoning deltas, tool results) is signalled here and *resets*
        // the idle deadline. So the timeout means "no progress for `task_dur`"
        // rather than a single wall-clock cap: a long-running but active
        // subagent is never killed, only a truly stalled step trips it. A small
        // bounded channel + non-blocking `try_send` keeps the signal lossy and
        // cheap (it is idempotent -- only the most recent real activity matters).
        let (act_tx, act_rx) = tokio::sync::mpsc::channel::<()>(16);
        // D1: shared flag distinguishing a *timeout* (we fired the child's hard
        // token ourselves) from a genuine parent steer (only the child token
        // fired). Both cancel the token the body's post-run check observes, so
        // without this signal the timeout would be misreported as "redirected
        // by parent steer". Set by `supervise` synchronously before the
        // Phase-2 await, so it is visible to that check.
        let timed_out = Arc::new(AtomicBool::new(false));
        let ctx = SuperviseCtx::snapshot(session, &call_id);
        // Detached mode (explicit `background: true` only): the call returns
        // at once and the child keeps running on its own task; its stream
        // and final result reach the parent through the session's
        // background hub (see `bg`). Anything else runs inline: the awaited
        // future is part of the batch and the run continues only when the
        // whole batch has reported.
        if background_requested(&tc.input) {
            return background_dispatch(
                launch,
                call_id,
                registry,
                &session.background,
                ctx,
                act_tx,
                act_rx,
                timed_out,
            );
        }
        let outcome = Arc::new(std::sync::Mutex::new(None));
        let sub = boxed_subagent_body(
            launch,
            call_id,
            registry,
            sink,
            act_tx,
            timed_out.clone(),
            outcome,
        );
        return supervise(ctx, sub, act_rx, sink, timed_out).await;
    }

    // Read-only execution gate (plan mode + sidecar): unadmitted tools AND
    // mutating bash are refused with a model-visible denial (names the
    // session, forbids retry, points at the escape hatch) so the model stops
    // attempting writes instead of looping; see bash_guard::gate for the
    // policy. The effective workdir is
    // resolved exactly like `tools::bash::execute` resolves it (`workdir`
    // input, else the session working dir): the classifier must judge
    // relative writes in the same directory the command will actually run in.
    let effective_workdir = tc
        .input
        .get("workdir")
        .and_then(|v| v.as_str())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| session.working_dir.clone());
    if let Some(denial) = crate::bash_guard::gate_async(
        &session.agent.kind,
        &session.agent.name,
        &tc.name,
        tc.input.get("command").and_then(|v| v.as_str()),
        &effective_workdir,
    )
    .await
    {
        return ToolOutput::err(denial);
    }
    // Latent execution gate (defence in depth): latent tools stay in the
    // registry even while hidden from the schema array, so a hallucinated
    // `question`/`ssh_pty` call would otherwise execute silently. Refuse
    // unless the live skill body still unlocks the tool. Sole exception: an
    // ask on an ATTACHED question hub - a live human channel that renders the
    // card for the user to answer or skip (the tool's own contract), so the
    // ask stays user-visible instead of being dropped on the floor.
    let unlocked = crate::tools::latent::latent_execution_allowed(
        &tc.name,
        session.skill_prompt_cloned().as_deref(),
    );
    let interactive_ask = tc.name == "question" && session.question_hub.is_attached();
    if !unlocked && !interactive_ask {
        return ToolOutput::err(format!(
            "tool `{}` is latent and its owning skill is not active; \
             activate the skill (e.g. `$task-plan`) before calling it",
            tc.name
        ));
    }
    let ctx = ToolContext {
        // Workflow-orchestrated sessions (DAG agent steps) expose their
        // step-scoped contract vars (e.g. OPENCODER_HOW_APPEND) here.
        extra_env: session.env_passthrough.clone(),
        session_id: session.id.clone(),
        message_id: tc.id.clone(),
        agent: session.agent.name.clone(),
        working_dir: session.working_dir.clone(),
        max_output: MAX_OUTPUT,
        proxy: session.config.network.proxy.clone(),
        // Agent-private tool dirs (file-based agents), colon-joined for the
        // bash tool's PATH prefix. `None` for builtin/plain sessions.
        tools_path: (!session.tools_path.is_empty()).then(|| {
            session
                .tools_path
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(if cfg!(windows) { ";" } else { ":" })
        }),
    };
    match registry.get(&tc.name) {
        Some(tool) => {
            let input = tc.input.clone();
            #[cfg(windows)]
            let input = if tc.name == "powershell"
                && (session.agent.kind == opencoder_core::AgentKind::Plan
                    || session.agent.name == "sidecar")
            {
                match crate::tools::command::powershell::prepare_read_only(
                    input
                        .get("command")
                        .and_then(|value| value.as_str())
                        .unwrap_or(""),
                    &effective_workdir,
                )
                .await
                {
                    Ok(command) => {
                        let mut prepared = input;
                        prepared["command"] = serde_json::Value::String(command);
                        prepared
                    }
                    Err(error) => {
                        return ToolOutput::err(if session.agent.name == "sidecar" {
                            crate::bash_guard::sidecar_denial(&tc.name, &error.to_string())
                        } else {
                            crate::bash_guard::plan_denial(&tc.name, &error.to_string())
                        });
                    }
                }
            } else {
                input
            };
            if matches!(tc.name.as_str(), "bash" | "powershell") && background_requested(&input) {
                let command = input.get("command").and_then(|v| v.as_str()).unwrap_or("");
                return super::bg_shell::dispatch(session, &effective_workdir, command, &ctx, sink)
                    .await;
            }
            let mut cancel_fut = std::pin::pin!(await_cancel(session));
            let mut turn_cancel_fut = std::pin::pin!(await_turn_cancel(session));
            let mut exec = std::pin::pin!(tool.execute(input, &ctx));
            // `None` exempts the tool from the safety net: the deadline future
            // never resolves, so only a cancel or the tool's own completion ends
            // the call. `bash` uses this — it runs in the foreground until it
            // exits and is killed via `/stop`, never timed out.
            let mut deadline: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                match timeout {
                    Some(d) => Box::pin(tokio::time::sleep(d)),
                    None => Box::pin(std::future::pending()),
                };
            // Keep the parent idle watchdog alive while a `build` subagent waits on
            // a long quiet foreground shell (compile/test/deploy); other subagents
            // (e.g. `explore`) stay subject to `task_timeout_secs` on stalled calls.
            let heartbeat_tx = (matches!(tc.name.as_str(), "bash" | "powershell")
                && session.agent.name == "build")
                .then(|| session.activity_tx.clone())
                .flatten();
            let heartbeat_step = (session.config.task_timeout() / 3)
                .clamp(Duration::from_millis(50), Duration::from_secs(5));
            let mut heartbeat = std::pin::pin!(tokio::time::sleep(heartbeat_step));
            loop {
                tokio::select! {
                    biased;
                    _ = &mut cancel_fut => break ToolOutput::err("interrupted"),
                    _ = &mut turn_cancel_fut => break ToolOutput::err("turn interrupted"),
                    _ = &mut deadline => break ToolOutput::err(format!(
                        "tool `{}` timed out after {} without producing a result",
                        tc.name,
                        fmt_dur(timeout.unwrap_or_default())
                    )),
                    o = &mut exec => break o.unwrap_or_else(|e| ToolOutput::err(format!("{e:#}"))),
                    _ = &mut heartbeat, if heartbeat_tx.is_some() => {
                        if let Some(tx) = &heartbeat_tx {
                            let _ = tx.try_send(());
                        }
                        heartbeat.as_mut().reset(tokio::time::Instant::now() + heartbeat_step);
                    }
                }
            }
        }
        None => ToolOutput::err(format!("unknown tool: {}", tc.name)),
    }
}

/// Hand a validated subagent launch off to a detached task and return at
/// once. The task runs the same `supervise` + body pair as the foreground
/// path, but reports through a [`ChannelSink`] instead of the parent's
/// borrowed sink, and sends the final [`ToolOutput`] as [`Incoming::Done`]
/// on the hub channel (an awaited send: the parent loop always drains it, so
/// the result is never lost). If the saturated channel shed the child's own
/// terminal `SubagentEnd`, a synthesized one is awaited-sent right before
/// that `Done` (`ChannelSink::missing_terminal_frame`). The child's cancel
/// token is registered on the hub so the run-scoped guard can still stop it
/// if the run ends first.
#[allow(clippy::too_many_arguments)]
fn background_dispatch(
    launch: SubagentLaunch,
    call_id: String,
    registry: &HashMap<String, ToolArc>,
    hub: &Arc<BackgroundHub>,
    ctx: SuperviseCtx,
    act_tx: mpsc::Sender<()>,
    act_rx: mpsc::Receiver<()>,
    timed_out: Arc<AtomicBool>,
) -> ToolOutput {
    hub.spawn_started(&call_id);
    hub.register_cancel(&call_id, launch.child_cancel.clone());
    // Snapshots for the panic fallback: the child's own cleanup never ran,
    // so the same side-effects `supervise` applies on grace expiry are
    // replicated here (task Cancelled, registries pruned, SubagentEnd).
    let cleanup = (
        ctx.store.clone(),
        ctx.child_cancels.clone(),
        ctx.child_turn_cancels.clone(),
        ctx.child_steer_gates.clone(),
        ctx.parent_id.clone(),
    );
    // Identity of the finished task, echoed by the "started in the
    // background" acknowledgement and carried by the result frame.
    let kind = launch.kind.clone();
    let name_echo = launch.name.clone();
    let call_id_echo = call_id.clone();
    let hub = Arc::clone(hub);
    let reg: HashMap<String, ToolArc> = registry.clone();
    let sink = ChannelSink::new(hub.sender());
    let done_tx = hub.sender();
    let outcome = Arc::new(std::sync::Mutex::new(None));
    tokio::spawn(async move {
        let sub = boxed_subagent_body(
            launch,
            call_id.clone(),
            &reg,
            &sink,
            act_tx,
            timed_out.clone(),
            outcome.clone(),
        );
        let run = AssertUnwindSafe(supervise(ctx, sub, act_rx, &sink, timed_out)).catch_unwind();
        let output = match run.await {
            Ok(output) => output,
            Err(payload) => {
                let (store, child_cancels, child_turn_cancels, child_steer_gates, parent_id) =
                    cleanup;
                force_cancel_subagent(
                    store,
                    child_cancels,
                    child_turn_cancels,
                    child_steer_gates,
                    &sink,
                    &parent_id,
                    &call_id,
                )
                .await;
                ToolOutput::err(format!("subagent panicked: {}", panic_message(&payload)))
            }
        };
        hub.remove_cancel(&call_id);
        // Terminal-frame guarantee: the child's own `SubagentEnd` may have
        // been shed by a saturated channel (`ChannelSink::emit` only warns).
        // Rebuild it from the result and queue it BEFORE `Done`, so the
        // parent forwards a terminal frame for this id before it injects the
        // result and the UI row never outlives the result. An awaited send,
        // same as `Done`: the parent loop always drains the channel.
        if let Some(terminal) = sink.missing_terminal_frame(&call_id, &output) {
            let _ = done_tx.send(Incoming::Event(terminal)).await;
        }
        let (done_name, done_persisted) = outcome
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .map(|o| (o.name, o.persisted))
            .unwrap_or((None, false));
        let _ = done_tx
            .send(Incoming::Done(BackgroundDone {
                call_id,
                output,
                name: done_name,
                persisted: done_persisted,
                kind: BackgroundKind::Subagent,
            }))
            .await;
    });
    let ack = match name_echo.as_deref() {
        Some(n) if !n.is_empty() => format!(
            "subagent \"{n}\" ({kind}) started in the background (task_id {call_id_echo}). Its result will be delivered as a message when it finishes. Continue with other work; do not poll or wait for it."
        ),
        _ => format!(
            "subagent `{call_id_echo}` ({kind}) started in the background. Its result will be delivered as a message when it finishes. Continue with other work; do not poll or wait for it."
        ),
    };
    ToolOutput::ok(ack)
}

/// Render a duration compactly (seconds when >= 1 s, milliseconds otherwise) so
/// the timeout messages read naturally for both the 10-minute default and the
/// sub-second durations used in tests.
pub(super) fn fmt_dur(d: Duration) -> String {
    if d.as_secs() >= 1 {
        format!("{}s", d.as_secs())
    } else {
        format!("{}ms", d.as_millis())
    }
}

#[cfg(test)]
#[path = "execute_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "execute_timeout_tests.rs"]
mod timeout_tests;

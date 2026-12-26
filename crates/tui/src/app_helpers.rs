//! Free-function helpers extracted from `app.rs` to keep that file under the
//! 800-line iteration cap. All are `pub(crate)` and re-exported by `app.rs`
//! (`pub(crate) use crate::app_helpers::*`), so existing call sites and the
//! `crate::app::*` test references keep resolving unchanged.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::Result;
use opencoder_core::{resolve_agent, Config, Endpoint};
use opencoder_llm::estimate;
use opencoder_session::{PendingModelPersist, SessionState};
use opencoder_store::{Delivery, SessionInput, Store, TursoStore};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::Terminal;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::chat::ChatView;
use crate::keymap::KeyBindings;
use crate::theme;
use crate::worker::UiCmd;

use crossterm::event::{KeyCode, KeyEvent};

#[cfg(test)]
#[cfg(test)]
pub(crate) use crate::resize::size_changed;
pub(crate) use crate::resize::{on_resize_event, poll_idle_resize};

/// Copy-paste-ready command to resume a session by id.
pub(crate) fn resume_hint(id: &str) -> String {
    format!("resume with: opencoder -s {id}")
}

/// Select one process-level model for both endpoint setup and post-resume
/// reapplication. Config loading applies `OPENCODER_MODEL`; CLI then wins.
pub(crate) fn preferred_explicit_model(cli: Option<&str>, env: Option<&str>) -> Option<String> {
    cli.or_else(|| env.filter(|model| !model.is_empty()))
        .map(str::to_string)
}

/// Re-apply the winning process-level model after a `/task` switch. Existing
/// rows persist model and metadata with rollback on failure; fresh rows retain
/// lazy creation. Startup uses the deferred twin below instead: awaiting two
/// write transactions here put a contended store on the first-frame path.
pub(crate) async fn reapply_session_model(
    session: &mut SessionState,
    model: &Option<String>,
) -> Result<Option<String>> {
    let m = match model.as_ref() {
        Some(model) => model,
        None => return Ok(None),
    };
    let changed = session.apply_explicit_model_and_persist(m).await?;
    Ok(changed.then(|| m.clone()))
}

/// Startup twin of [`reapply_session_model`]: apply the process-level model in
/// memory and return the durable write instead of awaiting it, so a resumed
/// row's model + metadata transactions never delay the first frame.
/// `Some(model)` pairs with a pending write; the model string is what changed.
pub(crate) fn reapply_session_model_deferred(
    session: &mut SessionState,
    model: &Option<String>,
) -> Option<PendingModelPersist> {
    session.apply_explicit_model_deferred(model.as_ref()?)
}

/// Run a deferred model write detached from the caller's critical path.
/// Best-effort by design: memory already holds the new model and the next
/// startup re-applies the same explicit model, so a failure is logged, never
/// surfaced as a startup error.
pub(crate) fn spawn_model_persist(pending: Option<PendingModelPersist>) {
    let Some(pending) = pending else {
        return;
    };
    tokio::spawn(async move {
        if let Err(error) = pending.persist().await {
            tracing::warn!(
                error = %format!("{error:#}"),
                "deferred explicit-model persist failed; memory keeps the new model and the next startup re-applies it"
            );
        }
    });
}

/// startup. Selects the provider whose name matches the `model`'s `provider/`
/// prefix via `Config::resolve_endpoint`, so a `model` like
/// `deepseek/deepseek-chat` resolves against `providers["deepseek"]` rather
/// than the legacy top-level `provider.base_url`. Extracted as a testable seam
/// for the startup path, which otherwise only runs inside `run`.
pub(crate) fn startup_endpoint(config: &Config) -> Result<Endpoint> {
    Ok(config.resolve_endpoint()?)
}

fn with_session_model_view(
    session: &SessionState,
    mut view: crate::chat::ChatView,
) -> crate::chat::ChatView {
    view.shared_model =
        crate::model_scope::shared_model(&session.config, session.model_overrides());
    view.model_overrides = session.model_overrides().cloned();
    view.model = session.effective_model();
    view.annotation_text = session.requirement.clone();
    view
}

/// Build the initial `ChatView` for `run_app`: replay persisted history for a
/// resumed session so the transcript is visible on startup, else a blank view.
pub(crate) async fn initial_chat_view(
    session: &SessionState,
    store: &Arc<dyn Store>,
) -> crate::chat::ChatView {
    if let Some(remote) = &session.harness.remote {
        return with_session_model_view(
            session,
            crate::chat::ChatView {
                agent: remote.label(),
                remote: true,
                ..Default::default()
            },
        );
    }
    // Cold-start floor = subtask folds recorded in the runtime registry;
    // message replay alone cannot see them.
    let registry = crate::remote::subtasks::load_registry(store, &session.id)
        .await
        .unwrap_or_default();
    let mut view = if !session.messages.is_empty() {
        crate::session_ui::replay_into_chat(
            &session.agent.name,
            &session.messages,
            store,
            &session.id,
            crate::subtask_registry::sum_tokens(&registry),
        )
        .await
    } else {
        crate::chat::ChatView {
            agent: crate::terminal_text::sanitize_single_line(&session.agent.name).into_owned(),
            ..Default::default()
        }
    };
    view.subtask_done = crate::subtask_registry::done_count(&registry);
    view.subtask_total = crate::subtask_registry::total_count(&registry);
    with_session_model_view(session, view)
}

/// Pre-`handle_key` intercepts that run while no modal is open: Esc or Ctrl+L
/// exits a subagent view back to the parent at FOLLOW MODE (bottom of view);
/// Ctrl+L additionally collapses all thinking + tool-output blocks and clears
/// the input; Ctrl+F forces a full-screen redraw.
/// Returns `true` when the key was consumed (caller should `continue` to the
/// next event).
///
/// Mode switching is deliberately not intercepted here: Ctrl+T falls through
/// to `handle_key`, which returns the explicit parent-agent switch action.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pre_key_intercept(
    k: KeyEvent,
    bindings: &KeyBindings,
    subagent_focus: &mut Option<usize>,
    follow: &mut bool,
    last_esc: &mut Option<Instant>,
    chat: &mut ChatView,
    input: &mut String,
    cursor_idx: &mut usize,
    needs_clear: &mut bool,
    sidecar_ask: &mpsc::Sender<crate::sidecar_ui::SidecarCmd>,
) -> bool {
    *needs_clear = false;
    // Sidecar ctx-switch: Esc DESTROYS the sidecar — the actor drops its
    // conversation (aborting an in-flight turn; partial usage still lands on
    // the main session) and every sidecar block is purged from the
    // transcript, so the parent view carries zero sidecar trace.
    if chat.sidecar_focus && k.code == KeyCode::Esc {
        crate::sidecar_ui::exit_panel(chat, sidecar_ask);
        *follow = true; // follow mode: render clamps scroll to bottom (render.rs)
        *last_esc = None;
        return true;
    }
    // Subagent ctx-switch: Esc exits to parent view.
    if subagent_focus.is_some() && k.code == KeyCode::Esc {
        *subagent_focus = None;
        *follow = true; // follow mode: render clamps scroll to bottom (render.rs)
        *last_esc = None;
        return true;
    }
    // collapse_blocks (default: Ctrl+L): collapse all thinking + tool-output
    // blocks, exit subagent view if in one, return to follow mode, clear input.
    if bindings.collapse_blocks.matches(&k) {
        if let Some(idx) = *subagent_focus {
            if let Some(crate::chat::ChatBlock::Subagent { view, .. }) = chat.blocks.get_mut(idx) {
                view.collapse_all_collapsible();
            }
            *subagent_focus = None;
            *last_esc = None;
        }
        // Same exit path for a focused sidecar box: DESTROY it (the sidecar
        // is a temporary bypass, not a transcript artifact), then fall
        // through to the parent-wide collapse below.
        if chat.sidecar_focus {
            crate::sidecar_ui::exit_panel(chat, sidecar_ask);
            *last_esc = None;
        }
        chat.collapse_all_collapsible();
        *follow = true; // follow mode: render clamps scroll to bottom (render.rs)
        input.clear();
        *cursor_idx = 0;
        return true;
    }
    // force_redraw (default: Ctrl+F): force a full-screen redraw. The caller
    // resets the terminal's diff buffer via `terminal.clear()`.
    if bindings.force_redraw.matches(&k) {
        *needs_clear = true;
        return true;
    }
    false
}

/// Decide what text to insert into the composer for a bracketed-paste event.
///
/// Dragging a file into the terminal delivers its path atomically — sometimes
/// with a trailing newline, surrounding quotes, a `file://` URI prefix, or
/// backslash-escaped spaces (terminals that quote paths containing spaces).
/// When the payload resolves to an existing file — absolute, or relative to
/// `workdir` (so a drag-pasted bare filename like `src/main.rs` also works) —
/// we echo its canonical absolute path; otherwise the raw text is returned
/// unchanged so ordinary text pastes keep working. Only payloads that point at
/// a real file on disk are rewritten, so a pasted word that is not a file is
/// never surprising.
pub(crate) fn paste_payload(payload: &str, workdir: &Path) -> String {
    // Drop a single trailing newline that many terminals append to pastes.
    let trimmed = payload
        .strip_suffix('\n')
        .or_else(|| payload.strip_suffix('\r'))
        .unwrap_or(payload);

    // Only single-line, non-empty payloads can be a file path.
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return payload.to_string();
    }

    // Strip surrounding single/double quotes and a possible `file://` scheme.
    let mut candidate = trimmed.trim_matches(|c| c == '\'' || c == '"');
    if let Some(rest) = candidate.strip_prefix("file://") {
        candidate = rest;
    }

    if let Some(full) = resolve_existing_path(candidate, workdir) {
        full.to_string_lossy().into_owned()
    } else {
        payload.to_string()
    }
}

/// If `candidate` points at an existing file, return its canonical absolute
/// form. Absolute paths are resolved directly; relative paths are resolved
/// against `workdir` (so a drag-pasted relative filename resolves to its full
/// path). Falls back to un-escaping backslash-escaped spaces that some
/// terminals insert when pasting paths containing spaces.
fn resolve_existing_path(candidate: &str, workdir: &Path) -> Option<PathBuf> {
    use std::borrow::Cow;
    let path = Path::new(candidate);
    let base: Cow<Path> = if path.is_absolute() {
        Cow::Borrowed(path)
    } else {
        Cow::Owned(workdir.join(candidate))
    };
    if let Ok(full) = base.canonicalize() {
        return Some(full);
    }
    // Some terminals escape spaces as "\ "; retry with them un-escaped.
    let unescaped: String = candidate.replace("\\ ", " ");
    if unescaped != candidate {
        let base2: std::path::PathBuf = if Path::new(&unescaped).is_absolute() {
            Path::new(&unescaped).to_path_buf()
        } else {
            workdir.join(&unescaped)
        };
        if let Ok(full) = base2.canonicalize() {
            return Some(full);
        }
    }
    None
}

pub(crate) fn mk_input_with_images(
    session_id: &str,
    delivery: Delivery,
    prompt: &str,
    display_text: Option<String>,
    images: &[String],
) -> SessionInput {
    SessionInput {
        seq: None,
        id: opencoder_session::runner::new_id(),
        session_id: session_id.to_string(),
        delivery,
        prompt: prompt.to_string(),
        images: images.to_vec(),
        display_text,
        admitted_seq: 0,
        promoted_seq: None,
    }
}

/// Drain pending clipboard/paste images into a plain URI vector, clearing the
/// pending buffer in one step. Every submit path (text, pure-skill, steer,
/// queue) uses this so an attached image is never silently dropped nor leaked
/// onto a later, unrelated submission.
#[cfg(test)]
pub(crate) fn drain_pending_images(pending: &mut Vec<(String, String)>) -> Vec<String> {
    let uris: Vec<String> = pending.iter().map(|(u, _)| u.clone()).collect();
    pending.clear();
    uris
}

/// Snapshot image URIs from the pending buffer **without** clearing it. Pair
/// with `pending_images.clear()` on the success path so images are only
/// consumed when the store write or worker dispatch actually succeeds —
/// avoiding silent data loss on store errors or dead workers.
pub(crate) fn snapshot_image_uris(pending: &[(String, String)]) -> Vec<String> {
    pending.iter().map(|(u, _)| u.clone()).collect()
}

/// Begin a new worker turn with a fresh, uncancelled cancellation token.
///
/// The loop's `cancel` handle and the worker's `sess.cancel` must point at the
/// same token so double-Esc still targets the live turn. Refreshing on every
/// turn start is what unblocks submission after a prior double-Esc abort —
/// without it `sess.cancel` stays permanently cancelled and `run_loop`'s
/// top-of-loop `is_cancelled()` check rejects every subsequent prompt. FIFO
/// ordering on the single-consumer command channel guarantees the worker
/// applies `ResetCancel` before processing the work command.
///
/// Returns `false` if the command channel is closed — i.e. the worker task has
/// died (panic or unexpected exit). The caller treats this as fatal: pushes a
/// marker and breaks. Because input collection runs on its own thread, the UI
/// stays interactive (Ctrl+C/D still work) so the user exits cleanly instead
/// of facing a wedged spinner.
pub(crate) async fn start_turn(
    cmd_tx: &mpsc::Sender<UiCmd>,
    cancel: &mut CancellationToken,
    turn_gen: &mut u64,
    cmd: UiCmd,
) -> bool {
    *turn_gen = turn_gen.wrapping_add(1);
    let fresh = CancellationToken::new();
    *cancel = fresh.clone();
    if cmd_tx
        .send(UiCmd::ResetCancel(fresh, *turn_gen))
        .await
        .is_err()
    {
        return false;
    }
    cmd_tx.send(cmd).await.is_ok()
}

/// Record that the worker task is gone and the session can no longer progress.
/// Called at every turn-start site when `start_turn` reports the worker dead;
/// the caller then breaks the main loop.
pub(crate) fn worker_dead(chat: &mut ChatView) {
    chat.push_marker(Line::from(Span::styled(
        "[worker stopped] session engine exited unexpectedly — please restart",
        Style::default().fg(theme::err_color()),
    )));
}

/// Estimated tokens of the system prompt that will accompany every request:
/// `agent.prompt + project instructions + environment block` plus the
/// latent-tool schemas an active skill unlocks and the one-line active-skill
/// tail reminder. The skill body itself no longer ships in the system text
/// (it moved to a transient tail message); the catalog-reminder tokens
/// (config-dependent, tiny) are not counted here.
/// Tracked separately from `ChatView::context_used` (which sums the streamed
/// transcript and resets on compaction) so the context meter reflects the
/// real request size — including the global `~/.opencoder/AGENTS.md` content,
/// which ships in the system prompt and consumes context like any other part.
/// Refresh the local active-skill mirrors from the shared `skill_prompt`
/// handle after the runner activated (or cleared) a skill at **consumption**
/// time (queue/steer drain resolved a `$name` token at the idle boundary).
/// The runner shares only the body, so the display name is derived from the
/// body's `> Source: .../skills/<name>/SKILL.md` prefix; `sys_tokens` is
/// re-estimated from the new body, and the `[act]` task-plan chip highlight
/// is re-derived. The early-return (body unchanged) path must keep the
/// caller's `plan_skill_active` value as-is: a yellow cleared by a steer/
/// queued input taking effect must not be revived by a later idle mirror
/// refresh. No-op while both sides agree.
/// Returns the pending background estimate (`sys_tokens_bg`) when the body
/// changed and one was requested, `None` on the no-op early return. The
/// ticker delivers the value via the shared slot; callers may also peek the
/// returned cell directly (tests do, for isolation).
pub(crate) fn refresh_skill_mirrors(
    skill_handle: &Arc<Mutex<Option<String>>>,
    active_skill: &mut Option<String>,
    active_skill_body: &mut Option<String>,
    sys_tokens: &mut u64,
    agent_name: &str,
    workdir: &Path,
    plan_skill_active: &mut bool,
) -> Option<crate::sys_tokens_bg::EstimateCell> {
    let body = skill_handle.lock().ok().and_then(|g| g.clone());
    if body == *active_skill_body {
        return None;
    }
    *active_skill = body
        .as_deref()
        .and_then(crate::skill_display::skill_name_from_body);
    *active_skill_body = body;
    // The estimate is plain FS IO — computed off the UI thread
    // (`sys_tokens_bg`) so the idle boundary never blocks on it; the anim
    // ticker backfills `sys_tokens` within one tick. A warm cache may
    // already be done.
    let estimate = crate::sys_tokens_bg::request(agent_name, workdir, active_skill_body.as_deref());
    if let Some(value) = crate::sys_tokens_bg::peek(&estimate) {
        *sys_tokens = value;
    }
    *plan_skill_active = crate::skill_persist::act_plan_highlight(active_skill.as_deref());
    Some(estimate)
}

pub(crate) fn sys_tokens_for(agent_name: &str, workdir: &Path, skill: Option<&str>) -> u64 {
    let config = opencoder_core::Config::load(workdir).unwrap_or_default();
    sys_tokens_for_config(agent_name, workdir, skill, &config)
}

pub(crate) fn sys_tokens_for_config(
    agent_name: &str,
    workdir: &Path,
    skill: Option<&str>,
    config: &opencoder_core::Config,
) -> u64 {
    let agent = match resolve_agent(agent_name) {
        Some(a) => a,
        None => return 0,
    };
    let mode = match agent.kind {
        opencoder_core::AgentKind::Act => opencoder_core::ConfigMode::Act,
        opencoder_core::AgentKind::Plan => opencoder_core::ConfigMode::Plan,
        _ => opencoder_core::ConfigMode::Shared,
    };
    let effective = config.effective_for_mode(mode);
    let text = opencoder_session::prompt::build_system_with_config(
        &agent, &effective, workdir, None, skill,
    )
    .text();
    let registry = opencoder_session::tools::registry();
    let tool_tokens = opencoder_session::tools::estimate_tool_schema_tokens_for_config(
        &agent, &effective, skill, &registry,
    );
    let tail = skill
        .and_then(opencoder_session::skill_context::source_path_from_body)
        .map(|path| opencoder_session::skill_context::reminder_text(&[], Some(path), None))
        .map(|t| estimate(&t))
        .unwrap_or(0);
    estimate(&text) as u64 + tool_tokens as u64 + tail as u64
}

/// Resolve inline `$name` skill tokens in `text`: strip them from the
/// returned text and, when at least one named skill resolves, activate it
/// (one-shot: armed for the run this prompt triggers, cleared at its end) by
/// updating the skill state and writing the resolved body into the
/// shared `Arc<Mutex<Option<String>>>` skill handle. Returns
/// `(clean_text, unresolved_names)` — names that appeared in tokens but matched
/// no discovered skill, so the caller can warn the user.
///
/// When no tokens are present the active skill is left untouched (still
/// armed).
/// When tokens are present but none resolve, the skill is likewise untouched
/// and every name is reported as unresolved. The shared skill handle is updated
/// directly before the caller issues `Prompt`, so the worker — which holds the
/// same `Arc` — observes the new skill on its next turn without a channel hop.
/// Core skill-token resolver: maps `$name` tokens against an *explicit*
/// skill slice instead of scanning `~/.opencoder/skills`. Taking skills as a
/// parameter removes the process-global `HOME` read entirely —
/// `std::env::set_var` is not thread-safe at the libc level, so under parallel
/// test execution a concurrent `getenv` could observe a transiently-wrong HOME
/// and spuriously mark a known skill unresolved. Production callers discover
/// skills via `opencoder_core::discover_skills()` and pass them in explicitly.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_skill_tokens_with(
    skills: &[opencoder_core::Skill],
    text: &str,
    active_skill: &mut Option<String>,
    active_skill_body: &mut Option<String>,
    sys_tokens: &mut u64,
    agent_name: &str,
    workdir: &Path,
    skill_handle: &Arc<Mutex<Option<String>>>,
) -> (String, Vec<String>) {
    let (clean, names) = crate::skill_token::extract_skill_tokens(text);
    if names.is_empty() {
        return (clean, Vec::new());
    }
    // Dedupe names preserving first-seen order.
    let mut seen = std::collections::HashSet::new();
    let mut unique: Vec<String> = Vec::new();
    for n in names {
        if seen.insert(n.clone()) {
            unique.push(n);
        }
    }
    let mut resolved_names: Vec<String> = Vec::new();
    let mut resolved_bodies: Vec<String> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    for n in &unique {
        if let Some(sk) = skills.iter().find(|s| &s.name == n) {
            resolved_names.push(sk.name.clone());
            resolved_bodies.push(opencoder_core::body_with_source(sk));
        } else {
            unresolved.push(n.clone());
        }
    }
    if !resolved_bodies.is_empty() {
        let body = resolved_bodies.join("\n\n");
        let display = resolved_names.join(", ");
        *active_skill = Some(display);
        *active_skill_body = Some(body.clone());
        *sys_tokens = sys_tokens_for(agent_name, workdir, Some(&body));
        *skill_handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(body);
    }
    // Rebuild `clean` so that ONLY resolved tokens are stripped — unresolved
    // `$name` bytes are preserved verbatim as literal text, preventing content
    // loss (e.g. a glued `$review1) task` keeps the `1)` instead of vanishing).
    let resolved_set: std::collections::HashSet<String> = resolved_names.iter().cloned().collect();
    let clean = crate::skill_token::strip_resolved_skill_tokens(text, &resolved_set);
    (clean, unresolved)
}

/// Resolves `$name` tokens against an *explicit* skill slice (typically
/// `discover_in(tempdir)`) and pushes a warning marker for unresolved skills.
/// The 9th arg (`chat`) is load-bearing: it lets the caller avoid a separate
/// `push_marker` round-trip after every submit/steer/queue. Production callers
/// discover skills via `opencoder_core::discover_skills()` and pass them in.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_and_warn_with(
    skills: &[opencoder_core::Skill],
    text: &str,
    active_skill: &mut Option<String>,
    active_skill_body: &mut Option<String>,
    sys_tokens: &mut u64,
    agent_name: &str,
    workdir: &Path,
    skill_handle: &Arc<Mutex<Option<String>>>,
    chat: &mut ChatView,
) -> (String, Vec<String>) {
    let (clean, unresolved) = apply_skill_tokens_with(
        skills,
        text,
        active_skill,
        active_skill_body,
        sys_tokens,
        agent_name,
        workdir,
        skill_handle,
    );
    if !unresolved.is_empty() {
        chat.push_marker(Line::from(Span::styled(
            format!("\u{26a0} unknown skill: {}", unresolved.join(", ")),
            Style::default().fg(theme::warn_color()),
        )));
    }
    (clean, unresolved)
}

/// Record a submitted/steered/queued input so Up/Down arrow can recall it,
/// WITHOUT echoing a transcript marker (the steer/queue panels already
/// display the text).
/// Transient flash for `KeyAction::QueueUnsupported`: a Tab-queue was
/// rejected because a running subagent is focused — the user should press
/// Enter to steer the subagent instead. Extracted from `app.rs` (file-size
/// cap); the parent session is deliberately left untouched by the caller.
pub(crate) fn queue_unsupported_flash(anim_tick: u32) -> (String, u32) {
    (
        "\u{26a0} tab queue not supported for subagents \u{2014} press Enter to steer".to_string(),
        anim_tick,
    )
}

/// Tab-queue submit arm body (extracted from `app.rs`, file-size cap): the
/// off-loop admitter owns the store write. On a failed hand-off (actor gone /
/// channel saturated) the temp row + images were already rolled back — flash
/// so the submit is not silently swallowed; the raw text stays recoverable
/// via ↑ history (push_history runs on every submit).
#[allow(clippy::too_many_arguments)]
pub(crate) fn queue_submit_flash(
    text: &str,
    tx: &mpsc::Sender<crate::queue_admitter::AdmitReq>,
    st: &mut crate::queue_admitter::AdmitUiState,
    queue_items: &mut Vec<(i64, String)>,
    pending_images: &mut Vec<(String, String)>,
    session_id: &str,
    turn: u64,
    anim_tick: u32,
    mode_flash: &mut Option<(String, u32)>,
) {
    if !crate::queue_admitter::handle_queue(
        text,
        tx,
        st,
        queue_items,
        pending_images,
        session_id,
        turn,
    ) {
        *mode_flash = Some((
            crate::queue_admitter::QUEUE_SUBMIT_FAILED_FLASH.to_string(),
            anim_tick,
        ));
    }
}

/// Parent keyboard-steer submit arm body (extracted from `app.rs`, file-size
/// cap): optimistic off-loop submit into `chat.steer_items` — no interrupt
/// (`>` remains that route via `steer_fire::fire_steer_interrupt`). On a
/// failed hand-off the temp row + images were already rolled back — flash;
/// the raw text stays recoverable via ↑ history.
#[allow(clippy::too_many_arguments)]
pub(crate) fn steer_submit_flash(
    tx: &mpsc::Sender<crate::queue_admitter::AdmitReq>,
    st: &mut crate::queue_admitter::AdmitUiState,
    steer_items: &mut Vec<(i64, String)>,
    pending_images: &mut Vec<(String, String)>,
    session_id: &str,
    raw: &str,
    turn: u64,
    anim_tick: u32,
    mode_flash: &mut Option<(String, u32)>,
) {
    if !crate::steer_admit::submit_steer(tx, st, steer_items, pending_images, session_id, raw, turn)
    {
        *mode_flash = Some((
            crate::steer_admit::STEER_SUBMIT_FAILED_FLASH.to_string(),
            anim_tick,
        ));
    }
}

/// Stable busy hint shared by direct shortcuts and textual mode commands:
/// a bare act/plan switch (Ctrl+T, `/act`, `/plan`) while a turn runs is
/// refused, never queued.
pub(crate) fn mode_switch_busy_flash(anim_tick: u32) -> (String, u32) {
    ("\u{26a0} 任务运行中不可切换状态".to_string(), anim_tick)
}

/// Busy hint for `/env` while a turn runs: its changes are acknowledged by
/// the worker between turns, so the menu is refused outright instead of
/// parking the UI loop on that ack. (`/model` and `/config` are not gated.)
pub(crate) fn config_menu_busy_flash(anim_tick: u32) -> (String, u32) {
    (
        "\u{26a0} 任务运行中不可切换配置 Env，请在任务结束后重试".to_string(),
        anim_tick,
    )
}

pub(crate) fn push_history(history: &mut Vec<String>, hist_idx: &mut Option<usize>, text: &str) {
    history.push(text.to_string());
    *hist_idx = None;
}

/// Echo a submitted prompt: `echo` is the model-facing text rendered as the
/// transcript user block (a compound control command's tail — the command
/// token itself never echoes), `history_text` is the raw input kept for
/// arrow-up recall. `first_prompt` (title source) stays keyed on the raw
/// input so slash-prefixed inputs keep being excluded.
pub(crate) fn push_user(
    chat: &mut ChatView,
    history: &mut Vec<String>,
    hist_idx: &mut Option<usize>,
    echo: &str,
    history_text: &str,
) {
    if chat.first_prompt.is_none() {
        let t = history_text.trim();
        if !t.is_empty() && !t.starts_with('/') {
            chat.first_prompt = Some(t.to_string());
        }
    }
    push_history(history, hist_idx, history_text);
    chat.blocks.push(crate::chat::ChatBlock::User {
        rendered: crate::markdown::render(echo),
    });
    chat.push_marker(Line::from(""));
    // Remember the echo across a TranscriptReset rebuild: a compound control
    // command (`/act_clear_context <tail>`) resets the view after this push
    // but before the tail is recorded, which would otherwise orphan the new
    // turn's ladder with no user boundary.
    if !echo.trim().is_empty() {
        chat.pending_turn_echo = Some(echo.to_string());
    }
}

/// Echo discipline for firing `/act_clear_context` (the confirm path): a
/// compound tail (`/act_clear_context <rest>`) runs as a real user turn in
/// the fresh context, so it is echoed and remembered across the
/// TranscriptReset rebuild — same rule as `push_user`. A BARE command
/// records nothing, and the fold discards the turn that produced any
/// remembered echo (e.g. left over from an interrupted in-flight turn, which
/// `cancel_running_turn` deliberately keeps): drop the residue so the
/// rebuild can never resurrect the cancelled turn's prompt.
pub(crate) fn echo_clear_context_fire(chat: &mut ChatView, text: &str) {
    match opencoder_session::consumed_echo_text(text) {
        Some(echo) => {
            chat.blocks.push(crate::chat::ChatBlock::User {
                rendered: crate::markdown::render(&echo),
            });
            chat.push_marker(Line::from(""));
            if !echo.trim().is_empty() {
                chat.pending_turn_echo = Some(echo);
            }
        }
        None => chat.pending_turn_echo = None,
    }
}

pub(crate) use opencoder_core::data_dir_for;

/// Open (creating its data dir if needed) the on-disk sqlite store rooted at
/// `workdir`. Best-effort dir creation: a mkdir failure is ignored via `.ok()`
/// so the subsequent store-open surfaces the real error. Extracted from
/// `app::run` to keep that file under the 800-line iteration cap.
pub(crate) async fn open_store(workdir: &Path) -> Result<Arc<dyn Store>> {
    let data_dir = data_dir_for(workdir);
    tokio::fs::create_dir_all(&data_dir).await.ok();
    Ok(Arc::new(
        TursoStore::open(data_dir.join("opencoder.db")).await?,
    ))
}

/// Force a full-screen redraw when `needs_clear` is set: clears the terminal
/// diff buffer so the next frame repaints every cell, then authorises the
/// render. Called after `pre_key_intercept` reports Ctrl+F. Extracted from
/// `app::run_app` to keep that file under the 800-line iteration cap.
pub(crate) fn apply_force_redraw<B: ratatui::backend::Backend>(
    needs_clear: bool,
    terminal: &mut Terminal<B>,
    render_pending: &mut bool,
    skip_next_render: &mut bool,
) {
    if needs_clear {
        let _ = terminal.clear();
        *render_pending = true;
        *skip_next_render = false;
    }
}

#[path = "app_mouse.rs"]
mod app_mouse;

pub(crate) use app_mouse::{collapse_view, handle_mouse, outcome_repaints_body, MouseOutcome};

#[cfg(test)]
#[path = "app_helpers_tests/mod.rs"]
mod tests;

/// Both startup and task switches use the same task worker routing.
pub(crate) fn start_worker(
    session: opencoder_session::SessionState,
    events: tokio::sync::mpsc::Sender<crate::worker::UiEvent>,
    commands: tokio::sync::mpsc::Receiver<crate::worker::UiCmd>,
    store: Arc<dyn Store>,
) -> (
    tokio::sync::mpsc::Sender<crate::sidecar_ui::SidecarCmd>,
    tokio::task::JoinHandle<()>,
) {
    let sidecar = crate::sidecar_ui::spawn_actor(&session, events.clone(), Some(store));
    (
        sidecar,
        crate::worker::spawn_task(session, commands, events),
    )
}

pub(crate) fn start_input() -> (
    tokio::sync::mpsc::Receiver<crossterm::event::Event>,
    Arc<std::sync::atomic::AtomicBool>,
) {
    let heartbeat = crate::supervisor::Heartbeat::new();
    let active = Arc::new(std::sync::atomic::AtomicBool::new(true));
    crate::supervisor::spawn(heartbeat.clone(), active.clone());
    let (input, _) = crate::input::spawn_input_pump(heartbeat);
    (input, active)
}

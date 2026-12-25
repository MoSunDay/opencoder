use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result};
use opencoder_core::{message::now_ms, resolve_agent, Config, Message, Role};
use opencoder_llm::ChatStream;
use opencoder_session::SessionEvent;
use opencoder_store::{SessionMeta, Store, TASK_TYPE_TODO};
use tokio_util::sync::CancellationToken;

use crate::{domain::json_contains, types::*};

pub struct TodoExecution {
    pub candidate: Candidate,
    pub gate: serde_json::Value,
}

#[allow(clippy::too_many_arguments)]
pub async fn execute(
    store: Arc<dyn Store>,
    client: Arc<dyn ChatStream>,
    config: Config,
    workdir: &Path,
    workflow: &WorkflowSpec,
    state: &WorkflowState,
    todo: &TodoSpec,
    context_mode: ContextMode,
    session_id: String,
    cancel: CancellationToken,
) -> Result<TodoExecution> {
    let agent =
        opencoder_core::agent::scope::with_root_sync(config.agent.agents_dir.clone(), || {
            resolve_agent(&todo.agent)
        })
        .with_context(|| format!("TODO {} has unknown agent {}", todo.id, todo.agent))?;
    if !agent.is_primary() || agent.name == "workflow" {
        anyhow::bail!(
            "TODO {} agent must be a non-workflow primary agent",
            todo.id
        );
    }
    let mut session = if context_mode == ContextMode::Resume {
        let existing = state
            .todos
            .get(&todo.id)
            .with_context(|| format!("state missing TODO {}", todo.id))?
            .active_session_id
            .as_deref()
            .context("resume requested without active session")?;
        opencoder_session::resume(
            store.clone(),
            existing,
            config,
            client,
            workdir.to_path_buf(),
        )
        .await?
    } else {
        prepare_session(&store, workflow, todo, &session_id, &config).await?;
        opencoder_session::SessionState::new(
            session_id,
            agent,
            config,
            client,
            workdir.to_path_buf(),
        )
        .with_store(store.clone())
        .mark_session_created()
    };
    session.cancel = Some(cancel);
    // TODO env takes effect at runtime: `metadata.env_vars` (stamped at
    // dispatch) rides env_passthrough into every tool subprocess (bash) and
    // the Codex harness process. Resume keeps harness-restored vars; the
    // bound TODO env wins on key conflicts (BTreeMap insert overwrites).
    let todo_env = crate::domain::env_passthrough_from_metadata(&workflow.metadata);
    if !todo_env.is_empty() {
        let mut merged: std::collections::BTreeMap<String, String> =
            session.env_passthrough.drain(..).collect();
        for (key, value) in todo_env {
            merged.insert(key, value);
        }
        session.env_passthrough = merged.into_iter().collect();
    }
    // Snapshot the transcript size before this run: on Resume the session
    // carries the previous attempt's messages, and only assistant messages
    // produced by THIS run are valid candidates.
    let watermark = session.messages.len();
    let prompt = focused_prompt(workflow, state, todo, context_mode)?;
    // B1: the session runner only surfaces events through this callback — the
    // old `|_| {}` dropped them, so required-tool-call gates never matched.
    // Mirror the web drain: persist every event through a flusher sink AND
    // keep it in memory so `evaluate_gate` sees the real ToolStart/ToolEnd
    // stream (no store round-trip, no SSE re-decode).
    let (sink, flusher) =
        opencoder_session::spawn_checked_event_flusher(store.clone(), session.id.clone());
    // `FnMut` owns its captures, so the buffer is shared through an Arc and
    // reclaimed lock-free via `Arc::into_inner` once the run settles.
    let events: Arc<Mutex<Vec<SessionEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let collected = events.clone();
    let persistence_error = Arc::new(Mutex::new(None));
    let sink_error = persistence_error.clone();
    let stop = session.cancel.clone();
    // The sink is a cheap clonable handle: only the clone moves into the
    // closure; the outer copy stays alive so it can be dropped right after
    // the run, closing the channel ahead of the final flusher await.
    let run_result = opencoder_session::run(&mut session, prompt, {
        let sink = sink.clone();
        move |ev| {
            if let Err(error) = sink.push(&ev) {
                *lock_recover(&sink_error) = Some(error.to_string());
                if let Some(stop) = &stop {
                    stop.cancel();
                }
            }
            lock_recover(&collected).push(ev);
        }
    })
    .await;
    // The flusher MUST be awaited (after dropping the sink) so the final
    // batch lands on the normal path and on run failure alike; only then is
    // the run error propagated.
    drop(sink);
    flusher.await.context("TODO event flusher stopped")??;
    if let Some(error) = lock_recover(&persistence_error).take() {
        anyhow::bail!("TODO event persistence failed: {error}");
    }
    run_result?;
    let events = match Arc::try_unwrap(events) {
        Ok(mutex) => mutex.into_inner().unwrap_or_else(|e| e.into_inner()),
        Err(shared) => std::mem::take(&mut *lock_recover(&shared)),
    };
    let raw = latest_new_assistant(&session.messages, watermark)
        .context("TODO agent returned no final candidate")?;
    let candidate = parse_candidate(&raw)
        .with_context(|| format!("TODO {} returned invalid candidate JSON: {raw}", todo.id))?;
    let gate = evaluate_gate(todo, &events);
    Ok(TodoExecution { candidate, gate })
}

/// Latest assistant text among messages appended after `watermark` (the
/// message-count snapshot taken before the run). Resume-mode sessions keep
/// the previous attempt's assistant transcript, so the watermark prevents a
/// stale candidate from being recycled when the current run produced no new
/// assistant message.
fn lock_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn latest_new_assistant(messages: &[Message], watermark: usize) -> Option<String> {
    messages
        .iter()
        .skip(watermark)
        .rev()
        .find(|message| message.role == Role::Assistant)
        .map(|message| message.text())
}

fn parse_candidate(raw: &str) -> Result<Candidate> {
    crate::json_output::parse(raw)
}

pub async fn prepare_session(
    store: &Arc<dyn Store>,
    workflow: &WorkflowSpec,
    todo: &TodoSpec,
    session_id: &str,
    config: &Config,
) -> Result<()> {
    let now = now_ms();
    store
        .create_session_with_model_overrides(
            &SessionMeta {
                kind: Some("todos".into()),
                id: session_id.into(),
                title: Some(format!("{} / {}", workflow.name, todo.title)),
                agent: Some(todo.agent.clone()),
                model: Some(config.model.clone()),
                workdir_hash: None,
                created_at: now,
                updated_at: now,
                summary: None,
                summary_seq: None,
                summary_images: Vec::new(),
                handoff_seq: None,
                handoff_plan: None,
                skill: None,
                task_type: Some(TASK_TYPE_TODO.into()),
                requirement: Some(todo.instructions.clone()),
            },
            Some(&opencoder_store::SessionModelOverrides::default()),
        )
        .await
}

fn focused_prompt(
    workflow: &WorkflowSpec,
    state: &WorkflowState,
    todo: &TodoSpec,
    context_mode: ContextMode,
) -> Result<String> {
    let context = crate::review::context::dispatch_context(workflow, state, todo, context_mode)?;
    crate::review::context::focused_prompt(&context)
}

fn evaluate_gate(todo: &TodoSpec, events: &[SessionEvent]) -> serde_json::Value {
    let starts: HashMap<&str, (&str, &serde_json::Value)> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolStart { id, name, input } => {
                Some((id.as_str(), (name.as_str(), input)))
            }
            _ => None,
        })
        .collect();
    let ends: HashMap<&str, bool> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolEnd { id, is_error, .. } => Some((id.as_str(), !*is_error)),
            _ => None,
        })
        .collect();
    let checks = todo
        .acceptance
        .required_tool_calls
        .iter()
        .map(|required| {
            let matched = starts.iter().any(|(id, (name, input))| {
                *name == required.name
                    && json_contains(input, &required.arguments_contains)
                    && ends.get(id).copied() == Some(required.result_ok)
            });
            serde_json::json!({"required":required,"matched":matched})
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "ok": checks.iter().all(|check| check["matched"] == true),
        "checks": checks
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCKED_CANDIDATE: &str = r#"{"status":"blocked","summary":"blocked","result":"none","verification":"failed","evidence_refs":[],"recovery_context":{"summary":"retry later","refs":[]}}"#;

    #[tokio::test]
    async fn prepare_session_persists_default_model_overrides() {
        let store: Arc<dyn Store> =
            Arc::new(opencoder_store::TursoStore::open_memory().await.unwrap());
        let todo = required_call_todo();
        let workflow = WorkflowSpec {
            schema_version: 1,
            id: "workflow".into(),
            name: "workflow".into(),
            objective: "objective".into(),
            constraints: vec![],
            todos: vec![todo.clone()],
            metadata: serde_json::Value::Null,
        };

        prepare_session(&store, &workflow, &todo, "todo-session", &Config::default())
            .await
            .unwrap();

        assert_eq!(
            store
                .get_session_model_overrides("todo-session")
                .await
                .unwrap(),
            Some(opencoder_store::SessionModelOverrides::default())
        );
    }

    #[test]
    fn candidate_parser_accepts_raw_and_single_fenced_json() {
        for value in [
            BLOCKED_CANDIDATE.to_string(),
            format!("```json\n{BLOCKED_CANDIDATE}\n```"),
            format!("```\n{BLOCKED_CANDIDATE}\n```"),
        ] {
            assert_eq!(
                parse_candidate(&value).unwrap().status,
                CandidateStatus::Blocked
            );
        }
    }

    #[test]
    fn candidate_parser_rejects_explanatory_text_around_json() {
        assert!(parse_candidate(&format!("result:\n{BLOCKED_CANDIDATE}")).is_err());
    }

    #[test]
    fn blocked_candidate_may_have_no_result() {
        let value = BLOCKED_CANDIDATE.replace("\"none\"", "null");
        assert_eq!(parse_candidate(&value).unwrap().result, None);
    }

    #[test]
    fn gate_requires_matching_start_and_successful_end() {
        let todo = TodoSpec {
            id: "x".into(),
            title: "x".into(),
            requirement_background: "x".into(),
            instructions: "x".into(),
            depends_on: vec![],
            agent: "act".into(),
            max_attempts: 1,
            acceptance: AcceptanceSpec {
                criteria: "x".into(),
                required_tool_calls: vec![RequiredToolCall {
                    name: "mcp__fk__tap".into(),
                    arguments_contains: serde_json::json!({"label":"A"}),
                    result_ok: true,
                }],
            },
            metadata: serde_json::Value::Null,
        };
        let events = vec![
            SessionEvent::ToolStart {
                id: "1".into(),
                name: "mcp__fk__tap".into(),
                input: serde_json::json!({"label":"A","x":1}),
            },
            SessionEvent::ToolEnd {
                id: "1".into(),
                name: "mcp__fk__tap".into(),
                output: "ok".into(),
                is_error: false,
                images: vec![],
            },
        ];
        assert_eq!(evaluate_gate(&todo, &events)["ok"], true);
    }

    fn required_call_todo() -> TodoSpec {
        TodoSpec {
            id: "x".into(),
            title: "x".into(),
            requirement_background: "x".into(),
            instructions: "x".into(),
            depends_on: vec![],
            agent: "act".into(),
            max_attempts: 1,
            acceptance: AcceptanceSpec {
                criteria: "x".into(),
                required_tool_calls: vec![RequiredToolCall {
                    name: "mcp__fk__tap".into(),
                    arguments_contains: serde_json::json!({"label":"A"}),
                    result_ok: true,
                }],
            },
            metadata: serde_json::Value::Null,
        }
    }

    fn assistant_text(id: &str, text: &str) -> Message {
        let mut message = Message::assistant(id);
        message.blocks = vec![opencoder_core::ContentBlock::text(text)];
        message
    }

    #[test]
    fn latest_new_assistant_ignores_pre_watermark_history() {
        let messages = vec![
            Message::user("u1", "previous attempt"),
            assistant_text("a1", BLOCKED_CANDIDATE),
        ];

        // Watermark at the transcript tail: nothing new was produced, so the
        // previous attempt's assistant message must NOT be recycled.
        assert_eq!(latest_new_assistant(&messages, messages.len()), None);
    }

    #[test]
    fn latest_new_assistant_prefers_post_watermark_message() {
        let stale = assistant_text("a1", BLOCKED_CANDIDATE);
        let fresh = assistant_text("a2", r#"{"status":"candidate"}"#);
        let mut messages = vec![Message::user("u1", "previous attempt"), stale.clone()];
        let watermark = messages.len();
        messages.push(Message::user("u2", "this run"));
        messages.push(fresh.clone());

        assert_eq!(
            latest_new_assistant(&messages, watermark),
            Some(r#"{"status":"candidate"}"#.to_string())
        );
        // Degenerate watermark keeps the historical "latest assistant" rule.
        assert_eq!(
            latest_new_assistant(&messages, 0),
            Some(r#"{"status":"candidate"}"#.to_string())
        );
        assert_eq!(stale.role, Role::Assistant);
        assert_eq!(fresh.role, Role::Assistant);
    }

    #[test]
    fn latest_new_assistant_skips_new_user_only_tail() {
        let messages = vec![
            assistant_text("a1", BLOCKED_CANDIDATE),
            Message::user("u2", "this run added no assistant message"),
        ];

        assert_eq!(latest_new_assistant(&messages, 1), None);
    }

    fn tool_start() -> SessionEvent {
        SessionEvent::ToolStart {
            id: "1".into(),
            name: "mcp__fk__tap".into(),
            input: serde_json::json!({"label":"A","x":1}),
        }
    }

    #[test]
    fn gate_rejects_when_required_call_missing() {
        let todo = required_call_todo();
        // Matching ToolStart but the stream ended before any ToolEnd arrived.
        let events = vec![tool_start()];

        let gate = evaluate_gate(&todo, &events);

        assert_eq!(gate["ok"], false);
        assert_eq!(gate["checks"][0]["matched"], false);
    }

    #[test]
    fn gate_rejects_errored_tool_end() {
        let todo = required_call_todo();
        let events = vec![
            tool_start(),
            SessionEvent::ToolEnd {
                id: "1".into(),
                name: "mcp__fk__tap".into(),
                output: "boom".into(),
                is_error: true,
                images: vec![],
            },
        ];

        let gate = evaluate_gate(&todo, &events);

        assert_eq!(gate["ok"], false);
        assert_eq!(gate["checks"][0]["matched"], false);
    }

    #[test]
    fn lock_recover_recovers_poisoned_mutex_without_panicking() {
        let shared = Arc::new(Mutex::new(vec![1u32]));
        let poisoner = shared.clone();
        let _ = std::thread::spawn(move || {
            let mut guard = poisoner.lock().unwrap();
            guard.push(2);
            panic!("intentional poison");
        })
        .join();
        assert!(shared.is_poisoned());
        let mut recovered = lock_recover(&shared);
        recovered.push(3);
        assert_eq!(*recovered, vec![1, 2, 3]);
    }
}

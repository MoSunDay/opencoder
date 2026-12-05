//! Failure-path truncation of a subagent result keeps its readback pointer
//! aligned with the STORED text.
//!
//! A failed child's result is the composed failure detail ("subagent failed:
//! <reason>" + the child's final text), capped at `subagent_result_max_chars`
//! with a `task_result(task_id, offset)` continuation. Before the fix the
//! store kept the child's bare text while the cap and the pointer were
//! computed over the detail, so the pointer's line offset was shifted by the
//! prefix lines and `task_result` resumed from the wrong line. Now the very
//! text that is persisted is the one that gets capped, so the visible head is
//! the first N chars of the stored text and the offset resumes exactly where
//! the head stopped.

use std::sync::Arc;

use opencoder_core::{Config, resolve_agent};
use opencoder_llm::{ChatStream, CompletedToolCall, LlmEvent, MockChatClient, Usage};
use opencoder_session::{SessionEvent, SessionState, run};
use opencoder_store::{Store, SubagentStatus, TursoStore};

/// Small enough to cut through the composed detail, past its two prefix lines.
const LIMIT: usize = 36;
const CHILD_TEXT: &str = "child partial text";
const TASK_ID: &str = "task-1";

fn completed(text: &str, tool_calls: Vec<CompletedToolCall>) -> LlmEvent {
    LlmEvent::Completed {
        text: text.into(),
        tool_calls,
        usage: Some(Usage {
            input_tokens: 5,
            output_tokens: 5,
            total_tokens: 10,
            ..Default::default()
        }),
    }
}

fn tool(id: &str, name: &str, input: serde_json::Value) -> CompletedToolCall {
    CompletedToolCall {
        id: id.into(),
        name: name.into(),
        input,
    }
}

/// A workdir holding one readable file, and a config capping results at `LIMIT`.
fn workdir_and_config() -> (tempfile::TempDir, Config) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("note.txt"), "a note\n").unwrap();
    let config = Config {
        model: "m/g".into(),
        subagent_result_max_chars: Some(LIMIT),
        ..Config::default()
    };
    (dir, config)
}

/// Split a capped result into its visible head and its trailing notice line.
fn split_notice(output: &str) -> (&str, &str) {
    output
        .rsplit_once('\n')
        .expect("the result carries a truncation notice")
}

fn tool_end<'a>(events: &'a [SessionEvent], name: &str) -> (&'a str, bool) {
    events
        .iter()
        .find_map(|ev| match ev {
            SessionEvent::ToolEnd {
                name: n,
                output,
                is_error,
                ..
            } if n == name => Some((output.as_str(), *is_error)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the {name} tool must end"))
}

#[tokio::test]
async fn failed_result_pointer_offsets_line_up_with_the_persisted_text() {
    let (dir, config) = workdir_and_config();
    let store: Arc<dyn Store> = Arc::new(TursoStore::open_memory().await.unwrap());
    // Parent: dispatch the child, page the rest back through `task_result`
    // at the offset the notice names (line 3, see below), then finish.
    // Child: a real recorded assistant turn (final text + a read), then a
    // hard stream failure.
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![completed(
                "delegating",
                vec![tool(
                    TASK_ID,
                    "task",
                    serde_json::json!({"prompt": "CHILD: look around", "subagent_type": "explore"}),
                )],
            )])
            .push_script(vec![completed(
                CHILD_TEXT,
                vec![tool(
                    "read-1",
                    "read",
                    serde_json::json!({"path": "note.txt"}),
                )],
            )])
            .push_script(vec![LlmEvent::Error("stream broke".into())])
            .push_script(vec![completed(
                "paging",
                vec![tool(
                    "tr-1",
                    "task_result",
                    serde_json::json!({"task_id": TASK_ID, "offset": 3}),
                )],
            )])
            .push_script(vec![completed("done", vec![])]),
    );
    let mut session = SessionState::new(
        "fail-trunc",
        resolve_agent("act").unwrap(),
        config,
        mock.clone() as Arc<dyn ChatStream>,
        dir.path().to_path_buf(),
    )
    .with_store(store.clone())
    .mark_session_created();

    let mut events = Vec::new();
    run(&mut session, "go".into(), |ev| events.push(ev))
        .await
        .unwrap();

    // The tool result the parent saw: the composed failure detail, capped.
    let (task_out, is_error) = tool_end(&events, "task");
    assert!(is_error, "a failed child surfaces as an error result");
    let (head, notice) = split_notice(task_out);
    assert!(
        head.starts_with("subagent failed: stream broke\n\n"),
        "the detail leads with the real failure reason: {head:?}"
    );

    // The stored text is the SAME text the head was cut from.
    let task = store
        .get_subagent_task(TASK_ID)
        .await
        .unwrap()
        .expect("the task row is persisted");
    let stored = task.result.expect("a finished task stores its result");
    assert!(matches!(task.status, SubagentStatus::Failed));
    assert_eq!(
        stored,
        format!("subagent failed: stream broke\n\n{CHILD_TEXT}")
    );
    assert_eq!(
        head, "subagent failed: stream broke\n\nchild",
        "the head is the first {LIMIT} chars, cut through the third line"
    );
    assert_eq!(
        stored.chars().take(LIMIT).collect::<String>(),
        head,
        "the visible head is exactly the first {LIMIT} chars of the stored text"
    );
    assert_eq!(
        notice,
        format!(
            "[truncated: first {LIMIT} of {} chars; full result is stored — \
             continue with task_result(task_id=\"{TASK_ID}\", offset=3)]",
            stored.chars().count()
        ),
        "the pointer names the stored total and the line after the head"
    );
    // Line 3 of the stored text resumes exactly where the head stopped.
    let mut lines = stored.lines();
    assert_eq!(lines.next(), Some("subagent failed: stream broke"));
    assert_eq!(lines.next(), Some(""));
    let continuation = lines.next().unwrap();
    assert_eq!(continuation, CHILD_TEXT);
    let head_last_line = head.rsplit('\n').next().unwrap();
    assert!(
        continuation.starts_with(head_last_line),
        "the cut line re-reads from its start: {continuation:?} vs {head_last_line:?}"
    );

    // `task_result` at the noticed offset reads back that continuation.
    let (page, _) = tool_end(&events, "task_result");
    assert!(
        page.contains(&format!("    3: {CHILD_TEXT}")),
        "offset 3 lands on the continuation line: {page}"
    );
    assert!(
        !page.contains("subagent failed:"),
        "no prefix line is re-read from offset 3: {page}"
    );
}

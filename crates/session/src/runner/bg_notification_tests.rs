//! Tests for the model-visible notification `bg_wait::notification` builds
//! from a finished background result: a synthetic user turn whose body is
//! ONLY the result text -- the same text an inline `task` call returns,
//! capped at the configured char limit -- with no harness boilerplate around
//! it. The display header and the synthetic flag are the UI-facing parts.
//! Injecting the notification into the transcript (`deliver_pending`) is
//! covered by the sibling `bg_delivery_tests.rs`.

use opencoder_core::Role;

use super::bg_delivery_tests::done;
use super::notification;

/// The model-visible body is ONLY the result text -- the same text an inline
/// `task` call returns -- with no harness boilerplate (no reminder header,
/// no task id / type / prompt / status lines). The display header and the
/// synthetic flag are the UI-facing parts and stay.
#[test]
fn notification_is_a_synthetic_user_message_with_header_and_result_body() {
    let m = notification(&done("call-123456789", "all good\nsecond line", false), 0);
    assert_eq!(m.role, Role::User);
    assert!(m.synthetic, "the notification is a synthetic user turn");
    assert_eq!(
        m.display.as_deref(),
        Some("background subagent call-123 finished"),
        "display echoes the first 8 id chars"
    );
    let body = m.text();
    assert_eq!(
        body, "all good\nsecond line",
        "the body is exactly the result text"
    );
    for boilerplate in [
        "[background subagent finished]",
        "task_id:",
        "subagent_type:",
        "prompt:",
        "status:",
        "result:\n",
        "call-123456789",
    ] {
        assert!(
            !body.contains(boilerplate),
            "no {boilerplate:?} in the model-visible body: {body}"
        );
    }
    // The header (UI only) is not part of what the model reads.
    assert!(!body.contains("background subagent"));
    // Every notification gets its own id.
    assert_ne!(m.id, notification(&done("call-1", "x", false), 0).id);
}

/// A failed result is carried verbatim too: the model reads the child's own
/// error text as-is (no status line, no prompt preview), so the transcript
/// never grows reminder templates around a failure either.
#[test]
fn notification_carries_a_failed_result_verbatim_without_boilerplate() {
    let m = notification(&done("call-9", "exploded", true), 0);
    assert!(m.synthetic);
    assert_eq!(m.text(), "exploded", "the failed result text is the body");
    assert_eq!(
        m.display.as_deref(),
        Some("background subagent call-9 finished"),
        "the display header still names the finished task"
    );
    assert!(
        !m.text().contains("status:"),
        "no status boilerplate: {}",
        m.text()
    );
}

/// The result text is capped at the configured char limit (the stored task
/// keeps the full text); the notice names the kept and total char counts.
/// `0` turns the cap off.
#[test]
fn notification_caps_the_result_at_the_char_limit() {
    let full = format!("{}TAIL", "r".repeat(50));
    let d = done("call-cap", &full, false);
    let capped = notification(&d, 10).text();
    assert_eq!(
        capped,
        format!(
            "{}\n[truncated: first 10 of {} chars]",
            "r".repeat(10),
            full.chars().count()
        ),
        "the body is the capped result plus the truncation notice"
    );
    assert!(!capped.contains("TAIL"), "nothing past the cap survives");
    // Exactly at the limit: untouched, no notice.
    let exact = notification(&done("call-exact", &"e".repeat(10), false), 10).text();
    assert_eq!(exact, "e".repeat(10));
    assert!(!exact.contains("truncated"));
    // 0 disables the cap.
    let off = notification(&d, 0).text();
    assert_eq!(off, full);
    // An empty result gets a visible placeholder body: an empty user message
    // is dropped by `lower_messages`, which would end the request on an
    // assistant turn (see `empty_result_notification_is_visible_on_wire`).
    assert_eq!(
        notification(&done("call-empty", "", false), 0).text(),
        "(no output)"
    );
}

/// An empty result must still reach the provider: the notification lowers to
/// a real `role:"user"` frame with non-empty content. Before the placeholder,
/// `push_user` dropped the empty user message and the request ended on an
/// assistant turn -- a shape some providers reject with HTTP 400.
#[test]
fn empty_result_notification_is_visible_on_wire() {
    let m = notification(&done("call-empty", "", false), 0);
    let wire = opencoder_llm::lower_messages(&[m]);
    assert_eq!(wire.len(), 1, "exactly one lowered frame, got {wire:?}");
    assert_eq!(wire[0]["role"], "user", "a user frame: {wire:?}");
    let content = wire[0]["content"].as_str().unwrap_or_default();
    assert_eq!(
        content, "(no output)",
        "the body is the placeholder, non-empty on the wire"
    );
    // The same for a failed child that produced nothing.
    let wire = opencoder_llm::lower_messages(&[notification(&done("call-9", "", true), 0)]);
    assert_eq!(wire.len(), 1);
    assert_eq!(wire[0]["role"], "user");
    assert_eq!(wire[0]["content"], "(no output)");
}

/// A task with a stored alias (subagent v43) names it in the UI header;
/// the model-visible body stays exactly the result text. An empty alias
/// falls back to the bare short-id header.
#[test]
fn notification_header_names_the_stored_alias_when_present() {
    let mut d = done("call-123456789", "all good", false);
    d.name = Some("calm-heron".into());
    let m = notification(&d, 0);
    assert_eq!(
        m.display.as_deref(),
        Some("background subagent calm-heron (call-123) finished"),
    );
    assert_eq!(
        m.text(),
        "all good",
        "the body is still only the result text"
    );

    let mut blank = done("call-223456789", "ok", false);
    blank.name = Some(String::new());
    assert_eq!(
        notification(&blank, 0).display.as_deref(),
        Some("background subagent call-223 finished"),
        "an empty alias falls back to the bare header"
    );
}

/// A persisted result is capped with the `task_result` continuation pointer
/// instead of the bare notice, and the cap is idempotent: the second cap at
/// the delivery site (same limit) leaves the body — pointer included —
/// untouched.
#[test]
fn notification_of_a_persisted_result_carries_the_task_result_pointer() {
    let full = format!("{}\nTAIL", "r".repeat(50));
    let mut d = done("call-ptr", &full, false);
    d.persisted = true;
    let body = notification(&d, 10).text();
    // Head "rrrrrrrrrr" holds no newline: offset 1 re-reads line 1.
    assert_eq!(
        body,
        format!(
            "{}\n[truncated: first 10 of 55 chars; full result is stored — \
             continue with task_result(task_id=\"call-ptr\", offset=1)]",
            "r".repeat(10)
        )
    );
    assert!(!body.contains("TAIL"), "nothing past the cap survives");

    // Re-delivering the already-truncated body under the same cap is a no-op.
    let mut again = done("call-ptr", &body, false);
    again.persisted = true;
    assert_eq!(notification(&again, 10).text(), body);
}

#[test]
fn shell_notification_uses_bg_read_pointer_and_concise_headers() {
    use super::super::bg::{BackgroundDone, BackgroundKind};
    use opencoder_core::ToolOutput;

    let ok_done = BackgroundDone {
        call_id: "bg-abc".into(),
        output: ToolOutput::ok("line1\nline2\nline3"),
        name: None,
        persisted: true,
        kind: BackgroundKind::Shell {
            exit_code: Some(0),
            cancelled: false,
            output_path: "/tmp/bg-abc.log".into(),
        },
    };
    let msg = notification(&ok_done, 8);
    assert!(msg.synthetic);
    assert_eq!(
        msg.display.as_deref(),
        Some("background shell bg-abc finished (exit 0)")
    );
    assert!(
        msg.text()
            .contains("bg(action=\"read\", id=\"bg-abc\", offset=2)"),
        "expected bg read pointer, got: {}",
        msg.text()
    );
    assert!(!msg.text().contains("task_result"));

    let cancelled_done = BackgroundDone {
        call_id: "bg-can".into(),
        output: ToolOutput::err(""),
        name: None,
        persisted: true,
        kind: BackgroundKind::Shell {
            exit_code: None,
            cancelled: true,
            output_path: "/tmp/bg-can.log".into(),
        },
    };
    let cancelled_msg = notification(&cancelled_done, 0);
    assert_eq!(
        cancelled_msg.display.as_deref(),
        Some("background shell bg-can finished (cancelled)")
    );
    assert_eq!(cancelled_msg.text(), "(no output)");
}

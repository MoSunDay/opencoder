//! Integration tests proving that explicit bash timeouts take effect without
//! being truncated by the 130 s default, that GNU `timeout` finishes cleanly
//! without racing foreground handoff, and that a `build` subagent running a
//! long foreground `bash` command survives its parent's idle watchdog.

use std::sync::Arc;

use opencoder_core::{resolve_agent, Config, Tool, ToolContext};
use opencoder_llm::{CompletedToolCall, LlmEvent, MockChatClient, Usage};
use opencoder_session::tools::bash::{resolve_foreground_timeout_secs, BashTool};
use opencoder_session::{run, SessionEvent, SessionState};
use serde_json::json;

fn tool_ctx(dir: &std::path::Path) -> ToolContext {
    ToolContext {
        extra_env: vec![],
        session_id: "sess-bash-timeout-effective".into(),
        message_id: "msg-bash-timeout-effective".into(),
        agent: "act".into(),
        working_dir: dir.to_path_buf(),
        max_output: 100_000,
        proxy: None,
        tools_path: None,
    }
}

#[test]
fn production_timeout_resolution_exceeds_130s_for_explicit_commands() {
    // Compiled against the non-cfg(test) library: defaults are 130 s real / 120 s display.
    assert_eq!(resolve_foreground_timeout_secs("echo hi"), (130, 120));

    for (cmd, expected_real, expected_display) in [
        ("timeout 300 cargo test", 310, 300),
        ("timeout -k 10 300s cargo test", 320, 300),
        (
            "timeout --signal=KILL --kill-after=15 5m cargo test",
            325,
            300,
        ),
        ("FOO=1 timeout 240 cargo test", 250, 240),
        ("env FOO=1 sudo -E timeout -k 5 4m make", 255, 240),
        ("if timeout 300 cargo test; then echo ok; fi", 310, 300),
        ("sleep 200", 320, 320),
        ("Start-Sleep -Seconds 240", 360, 360),
    ] {
        let (real, display) = resolve_foreground_timeout_secs(cmd);
        assert!(
            real > 130,
            "explicit command must exceed 130s default: `{cmd}` -> ({real}, {display})"
        );
        assert_eq!(
            (real, display),
            (expected_real, expected_display),
            "unexpected timeout resolution for `{cmd}`"
        );
    }

    // Compound command with a short timeout must not shrink below the 130s default.
    assert_eq!(
        resolve_foreground_timeout_secs("timeout 10 probe && cargo test"),
        (130, 120)
    );
}

#[cfg(unix)]
fn install_timeout_shim_if_missing(
    ctx: &mut opencoder_core::ToolContext,
) -> Option<tempfile::TempDir> {
    let has_gnu_timeout = std::process::Command::new("timeout")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    if has_gnu_timeout {
        return None;
    }
    let bin_dir = tempfile::tempdir().unwrap();
    let shim_path = bin_dir.path().join("timeout");
    let script = r#"#!/bin/sh
while [ $# -gt 0 ]; do
  case "$1" in
    -k|-s|--kill-after|--signal) shift 2 ;;
    --kill-after=*|--signal=*|-*) shift ;;
    *) break ;;
  esac
done
dur="${1%s}"
shift
"$@" &
child=$!
(
  sleep "$dur" &
  sp=$!
  trap 'kill -TERM "$sp" 2>/dev/null; exit 0' TERM INT
  wait "$sp" 2>/dev/null || exit 0
  kill -TERM "$child" 2>/dev/null
  sleep 1 &
  sp=$!
  wait "$sp" 2>/dev/null || exit 0
  kill -KILL "$child" 2>/dev/null
) >/dev/null 2>&1 &
watchdog=$!
wait "$child"
rc=$?
kill -TERM "$watchdog" 2>/dev/null
wait "$watchdog" 2>/dev/null
if [ "$rc" -eq 143 ] || [ "$rc" -eq 137 ]; then
  exit 124
fi
exit "$rc"
"#;
    std::fs::write(&shim_path, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    ctx.tools_path = Some(bin_dir.path().to_string_lossy().into_owned());
    Some(bin_dir)
}

#[tokio::test]
#[cfg(unix)]
async fn bash_explicit_gnu_timeout_forms_execute_cleanly_without_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = tool_ctx(dir.path());
    let _timeout_shim = install_timeout_shim_if_missing(&mut ctx);
    let tool = BashTool::default();

    for cmd in [
        "timeout 5 sleep 1; echo ok",
        "timeout -k 1 5s sleep 1; echo ok",
        "FOO=1 timeout 5 sleep 1; echo ok",
        "if timeout 5 sleep 1; then echo ok; fi",
    ] {
        let out = tool.execute(json!({"command": cmd}), &ctx).await.unwrap();
        assert!(!out.is_error, "command `{cmd}` failed: {}", out.content);
        assert!(
            out.content.contains("ok"),
            "`{cmd}` output: {}",
            out.content
        );
        assert!(
            !out.content.contains("[bash-timeout:"),
            "`{cmd}` must not hand off: {}",
            out.content
        );
    }
}

#[tokio::test]
#[cfg(unix)]
async fn bash_gnu_timeout_returns_exit_124_instead_of_racing_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = tool_ctx(dir.path());
    let _timeout_shim = install_timeout_shim_if_missing(&mut ctx);
    let tool = BashTool::default();

    for cmd in ["timeout 2 sleep 5", "timeout -k 1 2s sleep 5"] {
        let out = tool.execute(json!({"command": cmd}), &ctx).await.unwrap();
        assert!(
            out.is_error,
            "GNU timeout should exit non-zero (124), got: {}",
            out.content
        );
        assert!(
            out.content.contains("[exit code: 124]"),
            "expected GNU timeout exit 124 for `{cmd}`, got: {}",
            out.content
        );
        assert!(
            !out.content.contains("[bash-timeout:"),
            "GNU timeout `{cmd}` must not race OpenCoder handoff: {}",
            out.content
        );
    }
}

#[tokio::test]
#[cfg(unix)]
async fn build_subagent_long_bash_survives_short_task_watchdog() {
    // Parent configures a strict 1 s idle watchdog (`task_timeout_secs: Some(1)`),
    // while the `build` subagent executes a 2 s foreground bash command.
    // The shell activity heartbeat must keep the watchdog alive until bash exits.
    let mock = Arc::new(
        MockChatClient::new()
            .push_script(vec![LlmEvent::Completed {
                text: "delegating build".into(),
                tool_calls: vec![CompletedToolCall {
                    id: "build-watchdog-1".into(),
                    name: "task".into(),
                    input: json!({
                        "description": "run timed shell check",
                        "prompt": "run the 2s bash command and report output",
                        "subagent_type": "build"
                    }),
                }],
                usage: Some(Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                    total_tokens: 15,
                    ..Default::default()
                }),
            }])
            // Child (build) turn 1: execute a 2 s bash command (> 1 s task_timeout_secs).
            .push_script(vec![LlmEvent::Completed {
                text: "running bash".into(),
                tool_calls: vec![CompletedToolCall {
                    id: "build-bash-1".into(),
                    name: "bash".into(),
                    input: json!({"command": "timeout 5; sleep 2; echo build-watchdog-ok"}),
                }],
                usage: None,
            }])
            // Child (build) turn 2: summarize completion.
            .push_script(vec![LlmEvent::Completed {
                text: "build-watchdog-ok".into(),
                tool_calls: vec![],
                usage: None,
            }])
            // Parent turn 2: final response.
            .push_script(vec![LlmEvent::Completed {
                text: "all verified".into(),
                tool_calls: vec![],
                usage: None,
            }]),
    );

    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        model: "m/g".into(),
        task_timeout_secs: Some(1),
        subagent_drain_secs: Some(2),
        ..Config::default()
    };
    let mut session = SessionState::new(
        "sess-build-watchdog",
        resolve_agent("act").unwrap(),
        cfg,
        mock,
        dir.path().to_path_buf(),
    );

    let mut subagent_end_ok = None;
    let mut subagent_end_summary = String::new();
    let mut tool_outputs = Vec::new();
    run(&mut session, "run build check".into(), |ev| match ev {
        SessionEvent::SubagentEnd { ok, summary, .. } => {
            subagent_end_ok = Some(ok);
            subagent_end_summary = summary;
        }
        SessionEvent::ToolEnd { name, output, .. } if name == "task" => {
            tool_outputs.push(output);
        }
        _ => {}
    })
    .await
    .unwrap();

    assert_eq!(
        subagent_end_ok,
        Some(true),
        "build subagent should survive short watchdog during active bash; summary={subagent_end_summary}"
    );
    assert!(
        tool_outputs.iter().any(|o| o.contains("build-watchdog-ok")),
        "expected build result containing build-watchdog-ok, got: {tool_outputs:?}"
    );
    assert!(
        tool_outputs
            .iter()
            .all(|o| !o.contains("timed out") && !o.contains("[bash-timeout:")),
        "unexpected timeout/handoff in build result: {tool_outputs:?}"
    );
}

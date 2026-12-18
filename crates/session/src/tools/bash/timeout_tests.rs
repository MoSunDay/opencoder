use super::*;

const DEFAULT_TIMEOUT: u64 = 130;
const DEFAULT_DISPLAY: u64 = 120;

fn resolved(command: &str) -> ResolvedTimeout<'_> {
    resolve(command, DEFAULT_TIMEOUT, DEFAULT_DISPLAY)
}

#[test]
fn legacy_prefix_is_stripped_and_uses_compatible_test_floor() {
    assert_eq!(LEGACY_PROD_MIN_TIMEOUT_SECS, 120);
    assert_eq!(
        resolved("timeout 2; sleep 5"),
        ResolvedTimeout {
            command: " sleep 5",
            timeout_secs: 2,
            display_secs: 2,
        }
    );
    assert_eq!(
        resolved("timeout 5m; cargo test"),
        ResolvedTimeout {
            command: " cargo test",
            timeout_secs: 300,
            display_secs: 300,
        }
    );
    assert_eq!(resolved("timeout 7;").command, "");
}

#[test]
fn real_timeout_adds_margin_and_retains_command() {
    assert_eq!(
        resolved("timeout 10 cargo test"),
        ResolvedTimeout {
            command: "timeout 10 cargo test",
            timeout_secs: 40,
            display_secs: 30,
        }
    );
    assert_eq!(
        resolved("echo begin; timeout 300 task"),
        ResolvedTimeout {
            command: "echo begin; timeout 300 task",
            timeout_secs: 310,
            display_secs: 300,
        }
    );
    assert_eq!(
        resolved("timeout 900 task"),
        ResolvedTimeout {
            command: "timeout 900 task",
            timeout_secs: 610,
            display_secs: 600,
        }
    );
    assert_eq!(resolved("timeout 45 task").display_secs, 45);
    assert_eq!(resolved("timeout 45 task").timeout_secs, 55);
}

#[test]
fn gnu_timeout_flags_and_kill_after_are_parsed_not_truncated_to_130s() {
    assert_eq!(
        resolved("timeout -k 15 300 cargo test"),
        ResolvedTimeout {
            command: "timeout -k 15 300 cargo test",
            timeout_secs: 325,
            display_secs: 300,
        }
    );
    assert_eq!(
        resolved("timeout --kill-after=10s --signal=KILL 5m cargo test"),
        ResolvedTimeout {
            command: "timeout --kill-after=10s --signal=KILL 5m cargo test",
            timeout_secs: 320,
            display_secs: 300,
        }
    );
    assert_eq!(
        resolved("timeout -s TERM --foreground --preserve-status -v 240s make"),
        ResolvedTimeout {
            command: "timeout -s TERM --foreground --preserve-status -v 240s make",
            timeout_secs: 250,
            display_secs: 240,
        }
    );
    assert_eq!(
        resolved("timeout -- 300 cargo test"),
        ResolvedTimeout {
            command: "timeout -- 300 cargo test",
            timeout_secs: 310,
            display_secs: 300,
        }
    );
    // Extreme -k grace is capped at MAX_KILL_AFTER_SECS (60).
    assert_eq!(resolved("timeout -k 999 300 task").timeout_secs, 370);
}

#[test]
fn duration_units_and_decimals_work_for_timeout_and_sleep() {
    assert_eq!(resolved("timeout 300s task").display_secs, 300);
    assert_eq!(resolved("timeout 5m task").display_secs, 300);
    assert_eq!(resolved("timeout 1h task").display_secs, 600);
    assert_eq!(resolved("timeout 180.5 task").display_secs, 181);
    assert_eq!(resolved("timeout 2.5m task").display_secs, 150);
    assert_eq!(resolved("timeout 0.5m task").display_secs, 30);

    assert_eq!(resolved("sleep 300s").timeout_secs, 420);
    assert_eq!(resolved("sleep 5m").timeout_secs, 420);
    assert_eq!(resolved("sleep 1h").timeout_secs, 720);
    assert_eq!(resolved("sleep 180.5").timeout_secs, 301);
    assert_eq!(resolved("sleep 2m 30s").timeout_secs, 270);
    assert_eq!(resolved("sleep 5s").timeout_secs, 150);
}

#[test]
fn env_assignments_wrappers_and_shell_keywords_preserve_command_position() {
    for cmd in [
        "RUST_LOG=debug timeout 300 cargo test",
        "A=1 B=\"hello world\" timeout 300s cargo test",
        "env FOO=1 timeout 300 cargo test",
        "env -u BAR FOO=1 timeout -k 5 300 cargo test",
        "sudo -E timeout 5m cargo test",
        "sudo -u app timeout 300 make",
        "time -p timeout 300 cargo test",
        "exec timeout 300 cargo test",
        "nice -n 5 timeout 300 cargo test",
        "stdbuf -oL timeout 300 cargo test",
        "/usr/bin/timeout 300 cargo test",
        "if timeout 300 cargo test; then echo ok; fi",
        "if check; then timeout 300 cargo test; fi",
        "! timeout 300 cargo test",
    ] {
        let r = resolved(cmd);
        assert!(
            r.timeout_secs >= 310 && r.display_secs == 300,
            "expected >=310s real / 300s display for `{cmd}`, got {r:?}"
        );
    }

    assert_eq!(
        resolved("while check; do sleep 200; done").timeout_secs,
        320
    );
    assert_eq!(resolved("FOO=1 /bin/sleep 200").timeout_secs, 320);
}

#[test]
fn compound_commands_never_shrink_below_default_or_longer_sleep() {
    // Short timeout before another untimed command keeps default 130s/120s.
    assert_eq!(
        resolved("timeout 10 curl -sf http://localhost/health && cargo test"),
        ResolvedTimeout {
            command: "timeout 10 curl -sf http://localhost/health && cargo test",
            timeout_secs: DEFAULT_TIMEOUT,
            display_secs: DEFAULT_DISPLAY,
        }
    );
    // Longer sleep is not truncated by a shorter sibling timeout.
    assert_eq!(resolved("sleep 500; timeout 45 command").timeout_secs, 620);
    // Largest command-position hint wins.
    assert_eq!(resolved("timeout 45 a; timeout 240 b").timeout_secs, 250);
    assert_eq!(resolved("timeout 45 a; timeout 240 b").display_secs, 240);
    assert_eq!(resolved("sleep 30; sleep 90").timeout_secs, 210);
}

#[test]
fn sleep_clamps_x_then_adds_the_full_padding() {
    assert_eq!(resolved("sleep 0").timeout_secs, 150);
    assert_eq!(resolved("sleep 500").timeout_secs, 620);
    assert_eq!(resolved("sleep 600").timeout_secs, 720);
    assert_eq!(resolved("sleep 700").timeout_secs, 720);
}

#[test]
fn quotes_comments_arguments_and_subsecond_polling_do_not_extend_timeout() {
    for command in [
        "echo 'sleep 500'",
        "echo \"timeout 500\"",
        "echo sleep 500",
        "echo ok # timeout 500",
        "timeout command",
        "timeout 0 cargo test",
        "timeout 5ms command",
        "sleep 0.2",
        "sleep 0.01",
        "while [ ! -f done ]; do sleep 0.01; done",
        "(echo hi 2>&1) | head",
    ] {
        assert_eq!(
            resolved(command).timeout_secs,
            DEFAULT_TIMEOUT,
            "must stay at default timeout for: {command}"
        );
    }
    assert_eq!(resolved("{ sleep 40; }").timeout_secs, 160);
}

#[test]
fn huge_values_saturate_then_cap() {
    assert_eq!(
        resolved("sleep 999999999999999999999999999").timeout_secs,
        720
    );
    assert_eq!(
        resolved("timeout 999999999999999999999999999 task").timeout_secs,
        610
    );
}

#[test]
fn powershell_start_sleep_resolves_cross_platform_without_130s_truncation() {
    assert_eq!(resolved("Start-Sleep 300").timeout_secs, 420);
    assert_eq!(resolved("Start-Sleep -Seconds 240").timeout_secs, 360);
    assert_eq!(resolved("start-sleep -s 180").timeout_secs, 300);
    assert_eq!(
        resolved(r"Microsoft.PowerShell.Utility\Start-Sleep -Seconds 200").timeout_secs,
        320
    );
    assert_eq!(
        resolved("Start-Sleep -Milliseconds 200000").timeout_secs,
        320
    );
    // Sub-second polling and quoted literals must stay at default 130s.
    assert_eq!(
        resolved("Start-Sleep -Milliseconds 500").timeout_secs,
        DEFAULT_TIMEOUT
    );
    assert_eq!(
        resolved("Write-Output 'Start-Sleep 500'").timeout_secs,
        DEFAULT_TIMEOUT
    );
}

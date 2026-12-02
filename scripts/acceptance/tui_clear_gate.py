#!/usr/bin/env python3
"""PTY acceptance probe for the TUI `/act_clear_context` gate (local mode).

Spawns the OpenAI-compatible SSE mock (scripts/mock-llm-saypairs.js) and, per
check, a fresh `opencoder tui --agent <act|plan>` on a pty (34x110) rendered
through pyte. Every check drives real keystrokes and asserts on the rendered
screen (whitespace-insensitive matching):
  check-1  act, idle    : type `/act_clear_context` + Enter -> mode flash
                         `清空上下文仅 plan 模式空闲时可用`; no countdown marker.
  check-2  plan, idle   : draft + Shift+Tab (\\x1b[Z in ONE write) -> countdown
                         `之后仅保留计划并执行`; Esc -> `已取消（回撤）` marker,
                         live chip gone, draft restored.
  check-3  plan, running: draft + Shift+Tab during a SLOW mock turn -> busy flash
                         `任务运行中不可切换状态`; draft kept; no countdown.
  check-4  plan, running: `/act_clear_context` + Enter in the composer (bracketed
                         paste) STEERS the running turn -> no busy flash, composer
                         cleared, and the runner applies the fold at the next
                         consumption point: `[plan]` flips to `[act]`, the steer
                         row is consumed and the follow-up turn finishes there.
                         The popup-picked command (typed key-by-key, the `/`
                         command popup intercepts) is the DIRECT fire path and
                         stays gated: busy flash, no countdown.
  check-5  plan, running: `/act_clear_context` + Tab (bracketed paste) QUEUES
                         the command -> no busy flash, `[queued]` row visible,
                         and the runner consumes it at the idle boundary with
                         the same `[plan]` -> `[act]` fold.

Usage: python3 scripts/acceptance/tui_clear_gate.py [--bin target/debug/opencoder] [--verbose] [--timeout 20]
Exit code 0 only when every check passes. Needs pyte + node. No real credentials (dummy
key `test`, loopback mock); HOME / XDG_DATA_HOME are isolated in a temp dir removed on exit.
"""
import argparse, codecs, fcntl, os, pty, re, select, shutil, signal, struct, subprocess
import sys, tempfile, termios, time, traceback, urllib.request
from pathlib import Path

import pyte

ROWS, COLS = 34, 110
REPO = Path(__file__).resolve().parents[2]
MOCK_JS = "scripts/mock-llm-saypairs.js"
MODEL = "openai/gpt-4o-mini"  # the mock answers any model id
API_KEY = "test"  # dummy credential for the loopback mock only
WELCOME = "欢迎"
CLEAR_CMD = "/act_clear_context"
SPINNER = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"
# Needles are whitespace-free on purpose (pyte / chip padding may add spaces).
MODE_FLASH = "plan模式空闲时可用"  # ⚠ 清空上下文仅 plan 模式空闲时可用
BUSY_FLASH = "任务运行中不可切换状态"  # ⚠ 任务运行中不可切换状态
COUNTDOWN = "之后仅保留计划并执行"  # "[clear] Ns …" echo / "→ ⠴ Ns …" chip
CANCEL = "已取消（回撤）"  # [clear] 已取消（回撤）— 上下文未清空
LIVE_CHIP = re.compile("→[" + SPINNER + r"]\d+s" + COUNTDOWN)
SLOW_VISIBLE = "Slowly"  # mock streams "Slowly done. 慢速完成" (10x600ms)
SLOW_DONE = "慢速完成"
STEER_ROW = "steer:" + CLEAR_CMD  # panel row `↳ steer: /act_clear_context`
QUEUE_ROW = "[queued]:" + CLEAR_CMD  # panel row `[queued]: /act_clear_context`

def norm(text):
    """Drop every whitespace char: pyte may pad wide glyphs, chips pad text."""
    return "".join(text.split())

def tail(screen, n=15):
    lines = [ln.rstrip() for ln in screen.split("\n")]
    while lines and not lines[-1].strip():
        lines.pop()
    return "\n".join("    " + ln for ln in lines[-n:])

def status_row(screen):
    return screen.split("\n")[-1]

def spinner_on(screen):
    """The status-bar spinner is present exactly while the parent turn runs."""
    return any(c in status_row(screen) for c in SPINNER)

def composer_has(screen, text):
    """`text` on the `❯ ` input line = the LAST ❯ row (`❯ User:` rows sit above)."""
    rows = [ln for ln in screen.split("\n") if "❯" in ln]
    return norm(text) in norm(rows[-1]) if rows else False

def free_port():
    import socket
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]

def start_mock():
    port = free_port()
    proc = subprocess.Popen(["node", MOCK_JS, str(port)], cwd=str(REPO),
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    mock = {"proc": proc, "port": port, "log": []}
    # Proxy-less opener: a host http_proxy must never intercept the loopback probe.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline and proc.poll() is None:
        try:
            opener.open(f"http://127.0.0.1:{port}/health", timeout=0.5).read()
            return mock
        except OSError:
            time.sleep(0.1)
    stop_mock(mock)
    raise RuntimeError(f"mock did not become healthy: {mock['log']}")

def stop_mock(mock):
    proc = mock["proc"]
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    if proc.stdout:
        try:
            mock["log"].extend(proc.stdout.read().splitlines()[-8:])
        except (OSError, ValueError):
            pass
        proc.stdout.close()

def spawn_tui(binary, root, agent, port, opts):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    home, workdir = root / f"home-{agent}", root / f"work-{agent}"
    for d in (home, workdir):
        d.mkdir(parents=True, exist_ok=True)
    # Allowlisted env: no inherited tokens/proxies; isolated HOME + XDG data.
    env = {"PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"), "LANG": "C.UTF-8",
           "TERM": "xterm-256color", "HOME": str(home), "XDG_DATA_HOME": str(root / "data"),
           "OPENAI_API_KEY": API_KEY, "OPENAI_BASE_URL": f"http://127.0.0.1:{port}/v1",
           "OPENCODER_MODEL": MODEL, "NO_PROXY": "127.0.0.1,localhost"}
    proc = subprocess.Popen([str(binary), "--workdir", str(workdir), "tui", "--agent", agent],
                            stdin=slave, stdout=slave, stderr=slave, env=env, start_new_session=True)
    os.close(slave)
    screen = pyte.Screen(COLS, ROWS)
    return {"master": master, "proc": proc, "agent": agent, "raw": bytearray(),
            "screen": screen, "stream": pyte.Stream(screen),
            "dec": codecs.getincrementaldecoder("utf-8")("replace"),
            "verbose": opts["verbose"], "timeout": opts["timeout"]}

def close_tui(t):
    if not t:
        return
    proc = t["proc"]
    try:
        if proc.poll() is None:
            try:
                os.write(t["master"], b"\x04")  # Ctrl+D: normal quit
            except OSError:
                pass
            for sig in (signal.SIGTERM, signal.SIGKILL):  # escalate to the process group
                try:
                    proc.wait(timeout=3)
                    break
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, sig)
    finally:
        try:
            os.close(t["master"])
        except OSError:
            pass

def pump(t, seconds=0.1):
    """Read the pty master for up to `seconds`, feeding pyte; return the screen."""
    deadline = time.monotonic() + seconds
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        if select.select([t["master"]], [], [], min(0.05, remaining))[0]:
            try:
                data = os.read(t["master"], 65536)
            except OSError:
                break
            if not data:
                break
            t["raw"].extend(data)
            t["stream"].feed(t["dec"].decode(data))
    return "\n".join(t["screen"].display)

def wait_until(t, pred, what, timeout=None):
    deadline = time.monotonic() + (timeout or t["timeout"])
    screen = ""
    while time.monotonic() < deadline:
        screen = pump(t, 0.05)
        if pred(screen):
            return screen
        if t["proc"].poll() is not None:
            break
    raise TimeoutError(f"timed out waiting for {what} (tui exit={t['proc'].poll()}, "
                       f"status={status_row(screen).strip()!r})")

def wait_for(t, needle, what, timeout=None):
    want = norm(needle)
    return wait_until(t, lambda s: want in norm(s), f"{what} [{needle}]", timeout)

def send(t, data):
    os.write(t["master"], data if isinstance(data, bytes) else data.encode())

def type_text(t, text, delay=0.02):
    """Keystroke-by-keystroke typing (what a user does; `/` opens the popup)."""
    for ch in text:
        send(t, ch)
        time.sleep(delay)

def paste_text(t, text):
    """Bracketed paste: lands verbatim in the composer (no `/` popup)."""
    send(t, "\x1b[200~" + text + "\x1b[201~")

def shift_tab(t):
    send(t, "\x1b[Z")  # ONE write: a fragmented CSI Z is eaten by the TUI EscGuard

def show(t, label):
    screen = pump(t, 0.3)
    if t["verbose"]:
        print(f"----- screen after {label} -----")
        for i, line in enumerate(screen.split("\n")):
            print(f"{i:2d}|{line.rstrip()}")
    return screen

def ready(t):
    """Composer ready: welcome text rendered, mode chip present, frames settled."""
    wait_for(t, WELCOME, "welcome text")
    wait_for(t, f"[{t['agent']}]", f"[{t['agent']}] status chip")
    time.sleep(0.4)

def wait_running(t):
    """SLOW turn in flight: first streamed words visible AND the status bar spins."""
    return wait_until(t, lambda s: SLOW_VISIBLE in norm(s) and spinner_on(s),
                      "SLOW turn streaming (Slowly + status spinner)")

def wait_turn_finished(t):
    """Turn end: final mock words visible and no spinner for >= 0.6s straight."""
    deadline, calm_since, screen = time.monotonic() + t["timeout"] + 10, None, ""
    while time.monotonic() < deadline:
        screen = pump(t, 0.1)
        if SLOW_DONE in norm(screen) and not spinner_on(screen):
            calm_since = calm_since or time.monotonic()
            if time.monotonic() - calm_since >= 0.6:
                return screen
        else:
            calm_since = None
    raise TimeoutError(f"turn did not finish; status={status_row(screen).strip()!r}")

def wait_idle(t):
    """Runner idle: no spinner for >= 0.6s straight (turn actually ended).

    Unlike wait_turn_finished this does NOT key on the SLOW mock text: the
    post-fold turn answers "Say-done" (the fold dropped the SLOW marker),
    so idleness is observed from the status bar alone.
    """
    deadline, calm_since, screen = time.monotonic() + t["timeout"] + 10, None, ""
    while time.monotonic() < deadline:
        screen = pump(t, 0.1)
        if not spinner_on(screen):
            calm_since = calm_since or time.monotonic()
            if time.monotonic() - calm_since >= 0.6:
                return screen
        else:
            calm_since = None
    raise TimeoutError(f"runner did not go idle; status={status_row(screen).strip()!r}")

def submit_slow(t, prompt):
    type_text(t, prompt)
    send(t, "\r")
    wait_running(t)

def begin(ctx, agent):
    close_tui(ctx["tui"])
    ctx["tui"] = None
    t = spawn_tui(ctx["binary"], ctx["root"], agent, ctx["mock"]["port"], ctx["opts"])
    ctx["tui"] = t
    return t

def check_act_idle_refuses(ctx):
    t = begin(ctx, "act")
    ready(t)
    type_text(t, CLEAR_CMD)
    show(t, "typing /act_clear_context (act, idle)")
    send(t, "\r")
    screen = wait_for(t, MODE_FLASH, "mode flash after Enter (act, idle)")
    show(t, "Enter on /act_clear_context (act, idle)")
    assert COUNTDOWN not in norm(screen), "countdown marker must not appear in act mode"
    assert not spinner_on(screen), "no turn must start"
    assert "[act]" in status_row(screen), "mode must stay act"
    time.sleep(1.0)
    screen = pump(t, 0.3)
    assert COUNTDOWN not in norm(screen) and CANCEL not in norm(screen), screen

def check_plan_idle_arm_cancel(ctx):
    t = begin(ctx, "plan")
    ready(t)
    type_text(t, "draft2")
    assert composer_has(pump(t, 0.2), "draft2"), "draft not typed"
    shift_tab(t)
    armed = wait_for(t, COUNTDOWN, "countdown after Shift+Tab (plan, idle)")
    show(t, "Shift+Tab (plan, idle)")
    assert LIVE_CHIP.search(norm(armed)), "live countdown chip expected"
    assert not composer_has(armed, "draft2"), "draft should be swallowed by the arm"
    send(t, "\x1b")  # Esc: lone byte, committed by the EscGuard after 80ms
    cancelled = wait_for(t, CANCEL, "cancel marker after Esc")
    show(t, "Esc (plan, armed)")
    assert not LIVE_CHIP.search(norm(cancelled)), "live countdown chip must be gone"
    assert composer_has(cancelled, "draft2"), "Esc 回撤 must restore the draft"
    time.sleep(0.8)
    screen = pump(t, 0.3)
    assert not LIVE_CHIP.search(norm(screen)) and not spinner_on(screen), screen
    assert "[plan]" in status_row(screen), "mode must stay plan"

def check_plan_running_shift_tab(ctx):
    t = begin(ctx, "plan")
    ready(t)
    submit_slow(t, "SLOW shift-tab probe")
    show(t, "SLOW turn running (check-3)")
    type_text(t, "draft")
    assert composer_has(pump(t, 0.2), "draft"), "draft not typed"
    shift_tab(t)
    busy = wait_for(t, BUSY_FLASH, "busy flash after Shift+Tab (plan, running)")
    show(t, "Shift+Tab (plan, running)")
    assert composer_has(busy, "draft"), "draft must stay in the composer"
    assert COUNTDOWN not in norm(busy) and not LIVE_CHIP.search(norm(busy)), "no arm while running"
    time.sleep(1.0)
    screen = pump(t, 0.3)
    assert COUNTDOWN not in norm(screen), "no countdown may appear while running"
    assert "[plan]" in status_row(screen), "no mode switch while running"
    wait_turn_finished(t)
    show(t, "turn finished (check-3)")
    assert composer_has(pump(t, 0.2), "draft"), "draft must survive the turn"

def check_plan_running_typed_command(ctx):
    t = begin(ctx, "plan")
    ready(t)
    # Popup path FIRST (session still plan): typed key-by-key, the `/`
    # command popup intercepts and dispatches the DIRECT fire path, which
    # stays gated while running (busy flash, no countdown, no arm).
    submit_slow(t, "SLOW popup-path probe")
    type_text(t, CLEAR_CMD)
    show(t, "typing /act_clear_context while running (command popup)")
    assert spinner_on(pump(t, 0.05)), "SLOW turn ended before Enter (timing)"
    send(t, "\r")
    busy = wait_for(t, BUSY_FLASH, "busy flash for popup-dispatched /act_clear_context")
    show(t, "Enter on typed /act_clear_context (plan, running)")
    assert COUNTDOWN not in norm(busy) and not LIVE_CHIP.search(norm(busy)), "no countdown"
    kept = composer_has(busy, CLEAR_CMD)
    print(f"INFO check-4 popup: command-popup path -> busy flash shown, no countdown; "
          f"command left in composer: {kept}")
    wait_turn_finished(t)
    assert "[plan]" in status_row(pump(t, 0.1)), "popup path must not switch mode"

    # Composer path (bracketed paste -> the composer owns the text): Enter
    # while running STEERS. No busy flash, the composer clears, the steer row
    # is admitted, and the runner applies the fold at its next consumption
    # point: [plan] -> [act], steer row consumed, follow-up turn finishes.
    submit_slow(t, "SLOW clear-command probe")
    paste_text(t, CLEAR_CMD)
    assert composer_has(pump(t, 0.3), CLEAR_CMD), "paste did not land in the composer"
    send(t, "\r")
    admitted = wait_until(t, lambda s: not composer_has(s, CLEAR_CMD),
                          "steer consumed the composer text")
    show(t, "Enter on pasted /act_clear_context (plan, running)")
    assert BUSY_FLASH not in norm(admitted), "steer must not be refused with the busy flash"
    assert COUNTDOWN not in norm(admitted) and not LIVE_CHIP.search(norm(admitted)), "no countdown"
    # The optimistic steer row can be transiently wiped by the authoritative
    # mirror rebuild (the store write contends on db_lock with the running
    # turn's flusher), so WAIT for the row instead of pinning this frame.
    wait_until(t, lambda s: STEER_ROW in norm(s), "steer row shows the admitted command")
    act = wait_for(t, "[act]", "fold applied at the boundary ([plan] -> [act])")
    show(t, "fold applied ([act] chip)")
    assert "[plan]" not in status_row(act), "plan chip must be gone after the fold"
    final = wait_idle(t)
    show(t, "post-fold turn finished (check-4)")
    assert STEER_ROW not in norm(final), "steer row must be consumed"
    assert BUSY_FLASH not in norm(final), "no late busy flash"
    assert not composer_has(pump(t, 0.2), CLEAR_CMD), "command must not return to the composer"

def check_plan_running_tab_queue(ctx):
    t = begin(ctx, "plan")
    ready(t)
    submit_slow(t, "SLOW queue-path probe")
    # Bracketed paste (the `/` popup owns typed keys, so paste is the only
    # way to hold the command in the composer), then Tab = the queue arm.
    paste_text(t, CLEAR_CMD)
    assert composer_has(pump(t, 0.3), CLEAR_CMD), "paste did not land in the composer"
    send(t, "\t")
    queued = wait_until(t, lambda s: QUEUE_ROW in norm(s),
                        "[queued] row for /act_clear_context")
    show(t, "Tab on pasted /act_clear_context (plan, running)")
    assert BUSY_FLASH not in norm(queued), "queueing must not be refused with the busy flash"
    assert COUNTDOWN not in norm(queued), "no countdown while running"
    assert composer_has(pump(t, 0.2), CLEAR_CMD) is False, "queue consumes the composer"
    act = wait_for(t, "[act]", "queued fold applied at the idle boundary ([plan] -> [act])")
    show(t, "queued fold applied ([act] chip)")
    assert "[plan]" not in status_row(act), "plan chip must be gone after the fold"
    final = wait_idle(t)
    show(t, "post-fold turn finished (check-5)")
    assert QUEUE_ROW not in norm(final), "queued row must be consumed"
    assert BUSY_FLASH not in norm(final), "no late busy flash"
    assert not composer_has(pump(t, 0.2), CLEAR_CMD), "command must not return to the composer"

CHECKS = [
    ("check-1", "act idle: /act_clear_context -> plan-only mode flash, no countdown", check_act_idle_refuses),
    ("check-2", "plan idle: Shift+Tab arms the countdown, Esc cancels (回撤)", check_plan_idle_arm_cancel),
    ("check-3", "plan running: Shift+Tab -> busy flash, draft kept, no countdown", check_plan_running_shift_tab),
    ("check-4", "plan running: Enter /act_clear_context steers, fold at boundary; popup path stays gated", check_plan_running_typed_command),
    ("check-5", "plan running: Tab /act_clear_context queues, fold at idle boundary", check_plan_running_tab_queue),
]

def run_checks(ctx):
    results = []
    for name, desc, fn in CHECKS:
        try:
            fn(ctx)
            print(f"PASS {name}: {desc}")
            results.append(True)
        except Exception as exc:  # AssertionError / TimeoutError / OSError
            print(f"FAIL {name}: {desc}\n    error: {exc}")
            t = ctx["tui"]
            if t and t["proc"].poll() is None:
                try:
                    print("    last screen lines:\n" + tail(pump(t, 0.3)))
                except OSError:
                    pass
            if ctx["opts"]["verbose"]:
                traceback.print_exc()
            results.append(False)
    return results

def cleanup(ctx):
    try:
        close_tui(ctx.get("tui"))
    except Exception:
        pass
    try:
        if ctx.get("mock"):
            stop_mock(ctx["mock"])
            lines = "".join("    mock: " + line + "\n" for line in ctx["mock"]["log"])
            print(lines, end="")
    except Exception:
        pass
    if ctx.get("root"):
        shutil.rmtree(ctx["root"], ignore_errors=True)

def parse_args(argv):
    parser = argparse.ArgumentParser(description="PTY acceptance probe for the TUI clear-context gate")
    parser.add_argument("--bin", default=str(REPO / "target/debug/opencoder"), help="opencoder binary")
    parser.add_argument("--verbose", action="store_true", help="print the full screen after each step")
    parser.add_argument("--timeout", type=float, default=20.0, help="seconds per wait (default 20)")
    return vars(parser.parse_args(argv))

def main(argv=None):
    opts = parse_args(argv)
    binary = Path(opts["bin"]).resolve()
    if not binary.is_file():
        print(f"binary not found: {binary}")
        return 2
    ctx = {"opts": opts, "binary": binary, "mock": None, "tui": None, "root": None}
    try:
        ctx["root"] = Path(tempfile.mkdtemp(prefix="opencoder-clear-gate-"))
        ctx["mock"] = start_mock()
        print(f"mock-llm-saypairs on 127.0.0.1:{ctx['mock']['port']}; binary={binary}")
        results = run_checks(ctx)
    finally:
        cleanup(ctx)
    print(f"{sum(results)}/{len(results)} checks passed")
    return 0 if results and all(results) else 1

if __name__ == "__main__":
    sys.exit(main())

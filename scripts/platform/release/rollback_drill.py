#!/usr/bin/env python3
"""Rehearse a storage-engine rollback between two control-plane server builds.

Each stop mode (default ``term,kill``) uses a fresh ``<data-root>/<mode>/{work,data}``: NEW starts,
creates a user and reads it back (snapshot); NEW stops (``term``: SIGTERM then SIGKILL after 30s,
``kill``: SIGKILL at once; snapshot again); OLD starts on the same data dir and must read the user
(rollback); OLD stops, NEW starts again and must read the user (roll-forward).
A scenario passes only when OLD starts, OLD reads the row and NEW reads it again.
Exit codes: 0 every scenario passed | 1 a scenario failed | 2 usage or setup error.
The startup token never appears in stdout, stderr or the JSON report.
"""
import argparse
import http.client
import json
import os
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

HOST = "127.0.0.1"
DEFAULT_PORT = 18931
POLL_FAST_SECONDS = 0.1  # startup window (first 3s): loopback probes are cheap, verdicts come sooner
POLL_SLOW_SECONDS = 0.5  # steady-state polling
REQUEST_TIMEOUT = 3  # socket timeout of every HTTP request
TERM_GRACE_SECONDS = 30
LOG_TAIL_LINES = 15
STOP_MODES = ("term", "kill")
WAL_FILE = "control.db-wal"
BUILD_KEYS = ("version_long", "git_commit", "git_dirty", "storage_engine")
HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))  # bypass environment proxies


def setup_error(message):
    print(f"rollback_drill: {message}", file=sys.stderr)
    return 2


def parse_args(argv):
    parser = argparse.ArgumentParser(prog="rollback_drill.py", description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--new", required=True, help="release candidate binary (writes first, reads again last)")
    parser.add_argument("--old", required=True, help="previous binary (must read what the new binary wrote)")
    parser.add_argument("--data-root", help="directory holding <mode>/{work,data}; default: a temp dir removed at the end")
    parser.add_argument("--keep", action="store_true", help="keep the auto-created data root")
    parser.add_argument("--base-port", type=int, default=DEFAULT_PORT, help="loopback port of every start (default %(default)s)")
    parser.add_argument("--stop-modes", default="term,kill", help="comma separated subset of term,kill (default term,kill)")
    parser.add_argument("--timeout", type=float, default=60, help="seconds to wait for /api/health per start (default %(default)s)")
    parser.add_argument("--report", help="write the full JSON report (never the token) to this path")
    args = parser.parse_args(argv)
    modes = [item.strip() for item in args.stop_modes.split(",") if item.strip()]
    if not modes or any(mode not in STOP_MODES for mode in modes):
        parser.error(f"--stop-modes must be a comma separated subset of {','.join(STOP_MODES)}")
    args.stop_modes = list(dict.fromkeys(modes))
    if not 1 <= args.base_port <= 65535:
        parser.error("--base-port must be a TCP port (1-65535)")
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    return args


def build_info(binary):
    """Return ({version_long, git_commit, git_dirty, ...}, None) or (None, reason)."""
    try:
        proc = subprocess.run([binary, "--build-info"], capture_output=True, text=True, timeout=REQUEST_TIMEOUT, check=False)
    except (OSError, subprocess.TimeoutExpired) as err:
        return None, f"--build-info failed for {binary}: {err}"
    for line in proc.stdout.splitlines():
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if isinstance(record, dict) and "version_long" in record:
            return {key: record[key] for key in BUILD_KEYS if key in record}, None
    return None, f"--build-info printed no build record for {binary} (exit {proc.returncode})"


def ensure_port_free(port):
    """Return None when nothing listens on the port, else a setup error message."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)  # ignore TIME_WAIT leftovers
        try:
            probe.bind((HOST, port))
            return None
        except OSError:
            return f"port {port} on {HOST} is already in use; stop the listener or pass --base-port"


def request(method, port, path, token, payload=None):
    """Return (status, decoded JSON or text). status is None when the request did not complete."""
    def decode(raw):
        try:
            return json.loads(raw.decode("utf-8", "replace"))
        except ValueError:
            return raw.decode("utf-8", "replace")

    data = None if payload is None else json.dumps(payload).encode()
    req = urllib.request.Request(f"http://{HOST}:{port}{path}", data=data, method=method)
    req.add_header("Authorization", f"Bearer {token}")
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with HTTP.open(req, timeout=REQUEST_TIMEOUT) as response:
            return response.status, decode(response.read())
    except urllib.error.HTTPError as err:
        return err.code, decode(err.read())
    except (OSError, http.client.HTTPException) as err:
        return None, f"{type(err).__name__}: {err}"


def find_user(port, token, name):
    """GET /api/users; return (status, whether the name is listed)."""
    status, body = request("GET", port, "/api/users", token)
    users = body.get("users") if isinstance(body, dict) else None
    names = [item.get("name") if isinstance(item, dict) else str(item) for item in users or []]
    return status, status == 200 and name in names


def wait_healthy(proc, port, token, timeout):
    """Poll /api/health until 200 {"ok": true}; give up when the process exits or time runs out."""
    started = time.monotonic()
    last = "no response yet"
    while True:
        elapsed = time.monotonic() - started
        if proc.poll() is not None:
            return {"ok": False, "seconds": round(elapsed, 2),
                    "error": f"process exited early with code {proc.returncode} (last: {last})"}
        status, body = request("GET", port, "/api/health", token)
        if status == 200 and isinstance(body, dict) and body.get("ok") is True:
            return {"ok": True, "seconds": round(elapsed, 2), "error": None}
        last = body if status is None else f"HTTP {status} {body}"
        if elapsed >= timeout:
            return {"ok": False, "seconds": round(elapsed, 2),
                    "error": f"not healthy within {timeout:g}s (last: {last})"}
        time.sleep(POLL_FAST_SECONDS if elapsed < 3 else POLL_SLOW_SECONDS)


def server_command(binary, port, mode_dir):
    return [binary, "--host", HOST, "--port", str(port), "--workdir", os.path.join(mode_dir, "work"),
            "--data-dir", os.path.join(mode_dir, "data"), "--token-file", os.path.join(mode_dir, "token"),
            "--web", "false"]


def start_server(command, log_path):
    """Spawn a server in its own session so signals reach its whole process group."""
    with open(log_path, "ab") as log:
        return subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log,
                                stderr=subprocess.STDOUT, start_new_session=True)


def stop_server(proc, mode):
    """Stop a server: 'term' = SIGTERM then SIGKILL after the grace period, 'kill' = SIGKILL now."""
    def signal_group(sig):
        try:
            os.killpg(proc.pid, sig)
        except ProcessLookupError:
            pass

    started = time.monotonic()
    result = {"mode": mode, "signal": None, "escalated": False, "already_exited": proc.poll() is not None}
    if not result["already_exited"]:
        result["signal"] = "KILL" if mode == "kill" else "TERM"
        signal_group(signal.SIGKILL if mode == "kill" else signal.SIGTERM)
        if mode != "kill":
            try:
                proc.wait(timeout=TERM_GRACE_SECONDS)
            except subprocess.TimeoutExpired:
                result["escalated"] = True
                signal_group(signal.SIGKILL)
        proc.wait()
    result.update(exit_code=proc.returncode, seconds=round(time.monotonic() - started, 2))
    return result


def snapshot(data_dir):
    """Return {filename: size} for every regular file directly inside data_dir."""
    files = {}
    with os.scandir(data_dir) as entries:
        for entry in entries:
            if entry.is_file(follow_symlinks=False):
                files[entry.name] = entry.stat(follow_symlinks=False).st_size
    return dict(sorted(files.items()))


def log_tail(path, token):
    """Return the last LOG_TAIL_LINES log lines with the token masked."""
    try:
        with open(path, "rb") as handle:
            lines = handle.read().decode("utf-8", "replace").splitlines()
    except OSError:
        return []
    return [line.replace(token, "<redacted>") for line in lines[-LOG_TAIL_LINES:]]


def run_phase(binary, key, mode_dir, port, token, timeout, action, stop_mode):
    """Start binary, wait for health, run action(port, token) -> dict, then stop. Never leaks a process."""
    log_path = os.path.join(mode_dir, f"{key}.log")
    phase = {"log": log_path, "start": "FAIL", "start_seconds": None, "start_error": None, "stop": None}
    proc = None
    try:
        proc = start_server(server_command(binary, port, mode_dir), log_path)
        health = wait_healthy(proc, port, token, timeout)
        phase.update(start="OK" if health["ok"] else "FAIL",
                     start_seconds=health["seconds"], start_error=health["error"])
        if health["ok"] and action is not None:
            phase.update(action(port, token))
    except OSError as err:
        phase["start_error"] = f"could not start {binary}: {err}"
    finally:
        if proc is not None:
            phase["stop"] = stop_server(proc, stop_mode)
    return phase


def run_scenario(new, old, mode, data_root, port, timeout):
    """Run one stop-mode scenario in a fresh <data_root>/<mode>/{work,data}; return a plain dict."""
    mode_dir = os.path.join(data_root, mode)
    if os.path.islink(mode_dir):
        os.unlink(mode_dir)
    elif os.path.isdir(mode_dir):
        shutil.rmtree(mode_dir)  # leftovers of an earlier run: every scenario starts fresh
    data_dir = os.path.join(mode_dir, "data")
    os.makedirs(data_dir)
    os.makedirs(os.path.join(mode_dir, "work"))
    token = secrets.token_urlsafe(32)
    fd = os.open(os.path.join(mode_dir, "token"), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as handle:
        handle.write(token + "\n")
    name = f"drill-{mode}-{secrets.token_hex(4)}"
    result = {
        "mode": mode, "port": port, "user": name, "data_dir": data_dir, "phases": {}, "snapshots": {},
        "wal_after_new_writes": None, "wal_after_stop": None, "log_tail": [], "log_tail_from": None,
        "precondition_error": None, "old_start": "SKIP", "old_read": "SKIP", "fwd_read": "SKIP", "passed": False,
    }

    def wal_state(files):
        return {"exists": WAL_FILE in files, "size": files.get(WAL_FILE, 0)}

    def create_user(port_, token_):
        status, _ = request("POST", port_, "/api/users", token_, {"name": name, "role": "viewer"})
        read_status, listed = find_user(port_, token_, name)
        result["snapshots"]["after_new_writes"] = snapshot(data_dir)
        result["wal_after_new_writes"] = wal_state(result["snapshots"]["after_new_writes"])
        return {"create_status": status, "read_status": read_status, "read_back": "OK" if listed else "FAIL"}

    def read_user(port_, token_):
        status, listed = find_user(port_, token_, name)
        return {"read_status": status, "read": "OK" if listed else "FAIL"}

    def keep_tail(key, path):
        result["log_tail_from"], result["log_tail"] = key, log_tail(path, token)

    first = run_phase(new, "new-1", mode_dir, port, token, timeout, create_user, mode)
    result["phases"]["new-1"] = first
    problem = None
    if first["start"] != "OK":
        problem = f"new binary failed to start: {first['start_error']}"
    elif not 200 <= (first.get("create_status") or 0) < 300:
        problem = f"new binary rejected user creation (HTTP {first.get('create_status')})"
    elif first["read_back"] != "OK":
        problem = "new binary did not list the user it just created"
    if problem:
        result["precondition_error"] = problem
        keep_tail("new-1", first["log"])
        return result
    result["snapshots"]["after_stop"] = snapshot(data_dir)
    result["wal_after_stop"] = wal_state(result["snapshots"]["after_stop"])
    previous = run_phase(old, "old", mode_dir, port, token, timeout, read_user, "term")
    result["phases"]["old"] = previous
    result["old_start"] = previous["start"]
    if previous["start"] == "OK":
        result["old_read"] = previous["read"]
    else:
        keep_tail("old", previous["log"])
    # The roll-forward also runs after a failed rollback: it shows whether the data dir survived it.
    again = run_phase(new, "new-2", mode_dir, port, token, timeout, read_user, "term")
    result["phases"]["new-2"] = again
    result["fwd_read"] = again["read"] if again["start"] == "OK" else "FAIL"
    result["passed"] = (result["old_start"], result["old_read"], result["fwd_read"]) == ("OK", "OK", "OK")
    return result


def print_scenario(scenario):
    phases, snapshots, build = scenario["phases"], scenario["snapshots"], scenario["build"]

    def print_files(title, files):
        print(f"{title}:")
        for line in [f"  {name}: {size}" for name, size in (files or {}).items()] or ["  (none)"]:
            print(line)

    print(f"=== scenario mode={scenario['mode']} port={scenario['port']} user={scenario['user']} ===")
    for label in ("new", "old"):
        print(f"{label} build: " + " ".join(f"{key}={build[label][key]}" for key in BUILD_KEYS if key in build[label]))
    print(f"data dir: {scenario['data_dir']}")
    first = phases["new-1"]
    print(f"new-1: start={first['start']} ({first['start_seconds']}s) "
          f"create_http={first.get('create_status')} read_back={first.get('read_back', 'n/a')}")
    if first["start"] != "OK":
        print(f"  start error: {first['start_error']}")
    print_files("snapshot after new writes", snapshots.get("after_new_writes"))
    stop = first.get("stop") or {}
    print(f"stop new-1: mode={stop.get('mode')} signal={stop.get('signal')} exit={stop.get('exit_code')} "
          f"escalated={stop.get('escalated')} ({stop.get('seconds')}s)")
    print_files("snapshot after stop", snapshots.get("after_stop"))
    wal = scenario["wal_after_stop"] or {"exists": False, "size": 0}
    print(f"wal after stop: {'present' if wal['exists'] else 'absent'} size={wal['size']}")
    for key, verdict_key in (("old", "old_read"), ("new-2", "fwd_read")):
        if key in phases:
            print(f"{key}: start={phases[key]['start']} ({phases[key]['start_seconds']}s) read={scenario[verdict_key]}")
            if phases[key]["start"] != "OK":
                print(f"  start error: {phases[key]['start_error']}")
    if scenario["precondition_error"]:
        print(f"precondition: {scenario['precondition_error']}")
    if scenario["log_tail"]:
        print(f"last log lines ({scenario['log_tail_from']}):")
        for line in scenario["log_tail"]:
            print(f"  {line}")
    print(f"VERDICT: old_start={scenario['old_start']} old_read={scenario['old_read']} "
          f"fwd_read={scenario['fwd_read']} -> {'PASS' if scenario['passed'] else 'FAIL'}")
    print()


def summary_table(scenarios):
    headers = ("mode", "old_start", "old_read", "fwd_read", "wal_after_stop", "result")
    rows = []
    for scenario in scenarios:
        wal = scenario["wal_after_stop"]
        wal_text = "unknown" if wal is None else (f"{wal['size']} bytes" if wal["exists"] else "absent")
        rows.append((scenario["mode"], scenario["old_start"], scenario["old_read"], scenario["fwd_read"], wal_text,
                     "PASS" if scenario["passed"] else "FAIL"))
    widths = [max(len(cell) for cell in column) for column in zip(headers, *rows)]
    line = "  ".join(f"{{:<{width}}}" for width in widths)
    return "\n".join(["=== summary ===", line.format(*headers).rstrip(),
                      line.format(*("-" * w for w in widths)),
                      *(line.format(*row).rstrip() for row in rows)])


def main(argv=None):
    args = parse_args(argv)
    binaries = {}
    for label in ("new", "old"):
        binaries[label] = shutil.which(getattr(args, label))
        if binaries[label] is None:
            return setup_error(f"binary not found or not executable: {getattr(args, label)}")
        binaries[label] = os.path.abspath(binaries[label])
    build = {}
    for label, binary in binaries.items():
        build[label], error = build_info(binary)
        if error:
            return setup_error(error)
    # An explicit data root is the caller's to keep; the default temp root is removed unless --keep.
    data_root, auto = (os.path.abspath(args.data_root), False) if args.data_root else (tempfile.mkdtemp(prefix="rollback-drill-"), True)
    os.makedirs(data_root, exist_ok=True)
    started_utc = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    scenarios = []
    try:
        for mode in args.stop_modes:
            error = ensure_port_free(args.base_port)
            if error:
                return setup_error(error)
            print(f"rollback_drill: scenario mode={mode} starting (data root {data_root})", file=sys.stderr, flush=True)
            scenario = run_scenario(binaries["new"], binaries["old"], mode, data_root, args.base_port, args.timeout)
            scenario["build"] = build
            print_scenario(scenario)
            scenarios.append(scenario)
    finally:
        report_inside = bool(args.report) and os.path.abspath(args.report).startswith(data_root + os.sep)
        if auto and not args.keep and not report_inside:
            shutil.rmtree(data_root, ignore_errors=True)
    overall = "PASS" if scenarios and all(item["passed"] for item in scenarios) else "FAIL"
    print(summary_table(scenarios))
    print(f"ROLLBACK DRILL: {overall}")
    if args.report:
        report = {"tool": "rollback_drill", "overall": overall, "started_utc": started_utc,
                  "finished_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                  "base_port": args.base_port, "timeout": args.timeout, "stop_modes": args.stop_modes,
                  "data_root": data_root, "build": build, "scenarios": scenarios}
        path = os.path.abspath(args.report)
        os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
        with open(path, "w", encoding="utf-8") as handle:
            json.dump(report, handle, indent=2)
            handle.write("\n")
        print(f"report: {path}")
    return 0 if overall == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())

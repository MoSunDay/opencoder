"""Hermetic tests for rollback_drill.py: a socket-level fake control plane stands in for the server."""
import json
import socket
import subprocess
import sys
from pathlib import Path

DRILL = Path(__file__).with_name("rollback_drill.py")

# The fake replaces the database with a JSON list file. Behaviour switches travel by environment:
#   FAKE_ROLE=new|old   which binary the process stands in for (set by the wrapper scripts)
#   FAKE_COMMIT=<char>  repeated 40 times as git_commit of --build-info
#   FAKE_OLD_REFUSES=1  old exits 3 at start when the database file already exists
#   FAKE_OLD_DROPS=1    old answers GET /api/users with an empty list
# A control.db-wal marker is written at start and removed on SIGTERM, so a SIGKILL leaves it behind.
FAKE_SERVER = r'''#!/usr/bin/env python3
import argparse
import json
import os
import signal
import socket
import sys
import threading

REASONS = {200: "OK", 201: "Created", 401: "Unauthorized", 404: "Not Found"}


def load(path):
    try:
        with open(path, encoding="utf-8") as handle:
            return json.load(handle)
    except (OSError, ValueError):
        return []


def save(path, users):
    temporary = path + ".tmp"
    with open(temporary, "w", encoding="utf-8") as handle:
        json.dump(users, handle)
    os.replace(temporary, path)


def reply(conn, status, payload):
    body = json.dumps(payload).encode()
    head = (f"HTTP/1.1 {status} {REASONS.get(status, 'Status')}\r\n"
            f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n")
    conn.sendall(head.encode() + body)


def read_request(conn):
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = conn.recv(65536)
        if not chunk:
            return None
        data += chunk
    head, _, rest = data.partition(b"\r\n\r\n")
    lines = head.decode("utf-8", "replace").split("\r\n")
    headers = {}
    for line in lines[1:]:
        key, _, value = line.partition(":")
        headers[key.strip().lower()] = value.strip()
    length = int(headers.get("content-length", "0"))
    while len(rest) < length:
        chunk = conn.recv(65536)
        if not chunk:
            break
        rest += chunk
    method, path = lines[0].split(" ")[:2]
    return method, path, headers, rest[:length]


def serve_conn(conn, state):
    with conn:
        conn.settimeout(5)
        try:
            parsed = read_request(conn)
        except (OSError, ValueError):
            return
        if parsed is None:
            return
        method, path, headers, body = parsed
        if headers.get("authorization") != f"Bearer {state['token']}":
            return reply(conn, 401, {"ok": False, "error": "unauthorized"})
        if method == "GET" and path == "/api/health":
            return reply(conn, 200, {"ok": True})
        if method == "POST" and path == "/api/users":
            name = json.loads(body.decode()).get("name")
            with state["lock"]:
                users = load(state["db"])
                users.append({"name": name, "role": "viewer"})
                save(state["db"], users)
            return reply(conn, 201, {"ok": True})
        if method == "GET" and path == "/api/users":
            with state["lock"]:
                users = load(state["db"])
            if state["role"] == "old" and os.environ.get("FAKE_OLD_DROPS") == "1":
                users = []
            return reply(conn, 200, {"users": users})
        reply(conn, 404, {"ok": False, "error": "not found"})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--build-info", action="store_true")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--workdir")
    parser.add_argument("--data-dir")
    parser.add_argument("--token-file")
    parser.add_argument("--web")
    args = parser.parse_args()
    if args.build_info:
        print(json.dumps({"version_long": "fake", "git_commit": os.environ.get("FAKE_COMMIT", "0") * 40,
                          "git_dirty": False}))
        return 0
    role = os.environ.get("FAKE_ROLE", "new")
    db = os.path.join(args.data_dir, "control.db")
    wal = os.path.join(args.data_dir, "control.db-wal")
    if role == "old" and os.environ.get("FAKE_OLD_REFUSES") == "1" and os.path.exists(db):
        print("fake old: refusing to open the existing database", file=sys.stderr, flush=True)
        return 3
    with open(args.token_file, encoding="utf-8") as handle:
        token = handle.read().strip()
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind((args.host, args.port))
    listener.listen(16)
    if not os.path.exists(db):
        save(db, [])
    with open(wal, "wb") as handle:
        handle.write(b"WAL marker " * 300)
    state = {"token": token, "db": db, "role": role, "lock": threading.Lock()}

    def on_term(signum, frame):
        try:
            os.unlink(wal)
        except OSError:
            pass
        os._exit(0)

    signal.signal(signal.SIGTERM, on_term)
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=serve_conn, args=(conn, state), daemon=True).start()


if __name__ == "__main__":
    sys.exit(main())
'''


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def write_executable(path, text):
    path.write_text(text)
    path.chmod(0o700)


def install_fakes(tmp_path):
    """Write the fake server plus two wrappers (new = commit 'a', old = commit 'b'); return their paths."""
    server = tmp_path / "fake_server.py"
    write_executable(server, FAKE_SERVER)
    for role, commit in (("new", "a"), ("old", "b")):
        write_executable(tmp_path / f"fake-{role}",
                         f'#!/bin/sh\nFAKE_ROLE={role} FAKE_COMMIT={commit} exec "{server}" "$@"\n')
    return tmp_path / "fake-new", tmp_path / "fake-old"


def drill_command(new, old, tmp_path, port=None):
    return [sys.executable, str(DRILL), "--new", str(new), "--old", str(old),
            "--data-root", str(tmp_path / "drill"), "--base-port", str(port or free_port()),
            "--timeout", "10", "--report", str(tmp_path / "report.json")]


def run_drill(tmp_path):
    new, old = install_fakes(tmp_path)
    result = subprocess.run(drill_command(new, old, tmp_path), capture_output=True, text=True, timeout=120)
    report_path = tmp_path / "report.json"
    return result, json.loads(report_path.read_text()) if report_path.exists() else None


def test_pass_when_old_reads_new_writes(tmp_path):
    result, report = run_drill(tmp_path)
    output = result.stdout + result.stderr
    assert result.returncode == 0, output
    assert report["overall"] == "PASS" and "ROLLBACK DRILL: PASS" in result.stdout
    assert report["build"]["new"]["git_commit"] == "a" * 40 and report["build"]["old"]["git_commit"] == "b" * 40
    assert "git_commit=" + "a" * 40 in result.stdout and "git_commit=" + "b" * 40 in result.stdout
    assert [scenario["mode"] for scenario in report["scenarios"]] == ["term", "kill"]
    for scenario in report["scenarios"]:
        assert (scenario["old_start"], scenario["old_read"], scenario["fwd_read"]) == ("OK", "OK", "OK")
        assert scenario["passed"] is True
        assert scenario["phases"]["new-1"]["create_status"] == 201
        assert scenario["snapshots"]["after_new_writes"]["control.db"] > 0
    token_path = tmp_path / "drill" / "term" / "token"
    token = token_path.read_text().strip()
    assert len(token) >= 40 and oct(token_path.stat().st_mode & 0o777) == "0o600"
    assert token not in output and token not in json.dumps(report)


def test_fail_when_old_cannot_start(tmp_path, monkeypatch):
    monkeypatch.setenv("FAKE_OLD_REFUSES", "1")
    result, report = run_drill(tmp_path)
    output = result.stdout + result.stderr
    assert result.returncode == 1, output
    assert report["overall"] == "FAIL" and "ROLLBACK DRILL: FAIL" in result.stdout
    assert "refusing to open" in result.stdout
    for scenario in report["scenarios"]:
        assert scenario["old_start"] == "FAIL" and scenario["old_read"] == "SKIP"
        assert scenario["phases"]["old"]["start_error"].startswith("process exited early with code 3")
        assert scenario["log_tail_from"] == "old" and any("refusing" in line for line in scenario["log_tail"])
        assert scenario["fwd_read"] == "OK"  # the data dir survived the refused rollback


def test_fail_when_old_loses_row(tmp_path, monkeypatch):
    monkeypatch.setenv("FAKE_OLD_DROPS", "1")
    result, report = run_drill(tmp_path)
    assert result.returncode == 1, result.stdout + result.stderr
    assert report["overall"] == "FAIL"
    for scenario in report["scenarios"]:
        assert (scenario["old_start"], scenario["old_read"], scenario["fwd_read"]) == ("OK", "FAIL", "OK")
        assert scenario["passed"] is False and scenario["log_tail"] == []


def test_usage_and_setup_errors(tmp_path):
    new, old = install_fakes(tmp_path)
    usage = subprocess.run([sys.executable, str(DRILL)], capture_output=True, text=True, timeout=60)
    assert usage.returncode == 2 and "usage:" in usage.stderr
    missing = subprocess.run(drill_command(tmp_path / "nonexistent", old, tmp_path),
                             capture_output=True, text=True, timeout=60)
    assert missing.returncode == 2 and "not found" in missing.stderr
    assert not (tmp_path / "report.json").exists()
    with socket.socket() as blocker:
        blocker.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        blocker.bind(("127.0.0.1", 0))
        blocker.listen(1)
        busy = subprocess.run(drill_command(new, old, tmp_path, port=blocker.getsockname()[1]),
                              capture_output=True, text=True, timeout=60)
    assert busy.returncode == 2 and "already in use" in busy.stderr
    assert not (tmp_path / "drill" / "term").exists()


def test_kill_mode_leaves_wal_and_still_passes(tmp_path):
    result, report = run_drill(tmp_path)
    assert result.returncode == 0, result.stdout + result.stderr
    by_mode = {scenario["mode"]: scenario for scenario in report["scenarios"]}
    for scenario in by_mode.values():
        assert scenario["snapshots"]["after_new_writes"]["control.db-wal"] > 0
        assert scenario["passed"] is True
    kill, term = by_mode["kill"], by_mode["term"]
    assert kill["phases"]["new-1"]["stop"]["signal"] == "KILL"
    assert kill["wal_after_stop"]["exists"] is True and kill["snapshots"]["after_stop"]["control.db-wal"] > 0
    assert term["phases"]["new-1"]["stop"]["signal"] == "TERM"
    assert "control.db-wal" not in term["snapshots"]["after_stop"]
    assert term["wal_after_stop"] == {"exists": False, "size": 0}
    assert "wal_after_stop" in result.stdout and "PASS" in result.stdout.split("=== summary ===")[1]

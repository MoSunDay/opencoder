#!/usr/bin/env python3
"""Hermetic tests for deploy-local.sh: fake bundle, stubbed systemctl/curl on PATH, no network."""

import hashlib
import json
import os
import pathlib
import subprocess

SCRIPT = pathlib.Path(__file__).with_name("deploy-local.sh")
COMMIT = "0123456789abcdef0123456789abcdef01234567"
TOKEN = "test-token-value"
PROBE_URL = "http://example.invalid/health"
MAIN = "opencoder-server"  # the default --binaries value


def write_executable(path, body):
    path.write_text(body, encoding="ascii")
    path.chmod(0o755)


def fake_binary(path, dirty=False):
    """Shell script answering --build-info with one JSON line, otherwise its name."""
    dirty_flag = "true" if dirty else "false"
    write_executable(path, f"""#!/bin/sh
if [ "$1" = "--build-info" ]; then
  echo '{{"version":"0.0.0","git_commit":"{COMMIT}","git_dirty":{dirty_flag},"protocol_version":1}}'
else
  echo "{path.name}"
fi
""")


def old_binary(name):
    return f"#!/bin/sh\necho old-{name}\n"


def build_bundle(root, names=(MAIN, "svc-b", "tool-c"), dirty=False):
    bundle = root / "bundle"
    (bundle / "bin").mkdir(parents=True)
    for name in names:
        fake_binary(bundle / "bin" / name, dirty=dirty)
    (bundle / "manifest.json").write_text(json.dumps({"commit": COMMIT, "files": {}}) + "\n")
    paths = sorted((bundle / "bin").iterdir()) + [bundle / "manifest.json"]
    lines = [f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.relative_to(bundle).as_posix()}" for p in paths]
    (bundle / "SHA256SUMS").write_text("\n".join(lines) + "\n")
    return bundle


STUB_SYSTEMCTL = """#!/bin/sh
printf '%s\\n' "$@" >>"${SYSTEMCTL_LOG:?}"
if [ -n "${SYSTEMCTL_STATE_FILE:-}" ]; then
  if [ -f "$SYSTEMCTL_STATE_FILE" ]; then echo "state:$(cat "$SYSTEMCTL_STATE_FILE")" >>"$SYSTEMCTL_LOG"; else echo "state:missing" >>"$SYSTEMCTL_LOG"; fi
fi
if [ "$1" = show ]; then  # `show -p Transient --value UNIT`: "yes" for units in SYSTEMCTL_TRANSIENT_UNITS, else "no"
  for unit in ${SYSTEMCTL_TRANSIENT_UNITS:-}; do
    if [ "$unit" = "$5" ]; then echo yes; exit 0; fi
  done
  echo no
fi
"""
UNIT_VERBS = ("stop", "start", "restart", "is-active", "show")
STUB_MOUNTPOINT = """#!/bin/sh
printf '%s\\n' "$@" >>"${MOUNTPOINT_LOG:?}"
for path in ${MOUNTPOINT_DIRS:-}; do  # `mountpoint -q PATH`: mount point for paths in MOUNTPOINT_DIRS
  if [ "$path" = "$2" ]; then exit 0; fi
done
exit 1
"""


def write_stubs(bin_dir, active=True):
    """systemctl/curl stand-ins: log argv to a file (never stdout) and exit as told by env.
    systemctl appends the content of SYSTEMCTL_STATE_FILE (or 'missing') after every call,
    so a test can tell whether a marker existed at the moment of the call. mountpoint
    answers -q per MOUNTPOINT_DIRS, so no test depends on the host's mounts."""
    bin_dir.mkdir()
    inactive = "" if active else '\n[ "$1" = is-active ] && exit 3'
    write_executable(bin_dir / "systemctl", STUB_SYSTEMCTL + inactive + "\nexit 0\n")
    write_executable(bin_dir / "mountpoint", STUB_MOUNTPOINT)
    write_executable(bin_dir / "curl", '#!/bin/sh\nprintf "%s\\n" "$@" >>"${CURL_LOG:?}"\nexit "${CURL_EXIT:-0}"\n')


def make_data_dir(tmp_path):
    """A persistent data directory in its pre-deploy state."""
    data = tmp_path / "data"
    data.mkdir()
    (data / "marker").write_text("old\n")
    return data


def scenario(tmp_path, dirty=False, old=(MAIN, "svc-b"), active=True):
    """Fake bundle, destination holding old files, token file and stubs. Returns (bundle, dest, env, token)."""
    write_stubs(tmp_path / "stub-bin", active=active)
    bundle = build_bundle(tmp_path, dirty=dirty)
    dest = tmp_path / "dest"
    dest.mkdir()
    for name in old:
        write_executable(dest / name, old_binary(name))
    token = tmp_path / "token"
    token.write_text(TOKEN + "\n")
    env = {
        **os.environ,
        "PATH": f"{tmp_path / 'stub-bin'}:{os.environ['PATH']}",
        "SYSTEMCTL_LOG": str(tmp_path / "systemctl.log"),
        "MOUNTPOINT_LOG": str(tmp_path / "mountpoint.log"),
        "CURL_LOG": str(tmp_path / "curl.log"),
        "DEPLOY_LOCAL_RETRY_DELAY": "0",
    }
    return bundle, dest, env, token


def run(*args, env):
    return subprocess.run([str(SCRIPT), *args], capture_output=True, text=True, env=env, timeout=120)


def deploy_args(bundle, dest, *extra):
    return ["deploy", "--bundle", str(bundle), "--dest-dir", str(dest), *extra]


def log_lines(env, name):
    path = pathlib.Path(env[name])
    return path.read_text().splitlines() if path.exists() else []


def restarts(env):
    lines = log_lines(env, "SYSTEMCTL_LOG")
    return [lines[i + 1] for i, line in enumerate(lines) if line == "restart"]


def systemctl_calls(env):
    """One argv list per systemctl invocation; the stub's 'state:' line, if any, is the last item."""
    calls = []
    for line in log_lines(env, "SYSTEMCTL_LOG"):
        if line in UNIT_VERBS:
            calls.append([line])
        else:
            calls[-1].append(line)
    return calls


def verbs(env):
    return [call[0] for call in systemctl_calls(env)]


def test_usage_without_command_and_help(tmp_path):
    result = run(env=os.environ)
    assert result.returncode == 1 and "Usage:" in result.stderr
    assert "Default: opencoder-server" in result.stderr
    result = run("--help", env=os.environ)
    assert result.returncode == 0 and "Exit codes: 0 ok | 1 usage | 2 verification" in result.stdout


def test_deploy_happy_path(tmp_path):
    bundle, dest, env, token = scenario(tmp_path)
    result = run(*deploy_args(bundle, dest, "--binaries", MAIN, "--binaries", "tool-c",
                              "--unit", "svc-a.service", "--unit", "svc-b.service",
                              "--probe", PROBE_URL, "--token-file", str(token), "--stamp", "t1"), env=env)
    output = result.stdout + result.stderr
    assert result.returncode == 0, output
    assert (dest / f"{MAIN}.bak.t1").read_text() == old_binary(MAIN)
    assert (dest / MAIN).read_bytes() == (bundle / "bin" / MAIN).read_bytes()
    assert (dest / "tool-c").read_bytes() == (bundle / "bin" / "tool-c").read_bytes()
    assert not (dest / "tool-c.bak.t1").exists()  # fresh install: nothing to back up
    assert restarts(env) == ["svc-a.service", "svc-b.service"]
    record = json.loads((dest / ".opencoder-local-deploy-t1.json").read_text())
    assert record["commit"] == COMMIT and record["stamp"] == "t1"
    assert record["binaries"] == {MAIN: str(dest / f"{MAIN}.bak.t1"), "tool-c": None}
    assert record["units"] == ["svc-a.service", "svc-b.service"]
    curl_args = log_lines(env, "CURL_LOG")
    assert f"Authorization: Bearer {TOKEN}" in curl_args and PROBE_URL in curl_args
    assert TOKEN not in output


def test_deploy_dry_run_changes_nothing(tmp_path):
    bundle, dest, env, token = scenario(tmp_path)
    before = {p.name: p.read_bytes() for p in dest.iterdir()}
    result = run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--probe", PROBE_URL,
                              "--token-file", str(token), "--stamp", "t1", "--dry-run"), env=env)
    assert result.returncode == 0, result.stderr
    for word in ("would install", "would back up", "would restart", "would probe"):
        assert word in result.stdout
    assert {p.name: p.read_bytes() for p in dest.iterdir()} == before
    assert not list(dest.glob("*.bak.*"))
    assert log_lines(env, "SYSTEMCTL_LOG") == [] and log_lines(env, "CURL_LOG") == []


def test_deploy_rejects_tampered_bundle(tmp_path):
    bundle, dest, env, token = scenario(tmp_path)
    with (bundle / "bin" / MAIN).open("ab") as stream:
        stream.write(b"# tampered\n")
    before = (dest / MAIN).read_bytes()
    result = run(*deploy_args(bundle, dest, "--stamp", "t1"), env=env)
    assert result.returncode == 2 and "checksum" in result.stderr
    assert (dest / MAIN).read_bytes() == before and not list(dest.glob("*.bak.*"))
    assert restarts(env) == []


def test_deploy_rejects_dirty_build_info_unless_allowed(tmp_path):
    bundle, dest, env, token = scenario(tmp_path, dirty=True)
    before = (dest / MAIN).read_bytes()
    result = run(*deploy_args(bundle, dest, "--stamp", "t1"), env=env)
    assert result.returncode == 2 and "dirty" in result.stderr
    assert (dest / MAIN).read_bytes() == before
    result = run(*deploy_args(bundle, dest, "--stamp", "t2", "--allow-dirty"), env=env)
    assert result.returncode == 0, result.stderr
    assert (dest / MAIN).read_bytes() == (bundle / "bin" / MAIN).read_bytes()


def test_deploy_aborts_on_symlink_or_special_dest(tmp_path):
    bundle, dest, env, token = scenario(tmp_path, old=(MAIN,))
    (dest / "svc-b").symlink_to(tmp_path / "versions" / "svc-b")  # versioned layout on disk
    result = run(*deploy_args(bundle, dest, "--binaries", MAIN, "--binaries", "svc-b",
                              "--unit", "svc-a.service", "--stamp", "t1"), env=env)
    assert result.returncode == 3 and "symlink" in result.stderr
    assert (dest / "svc-b").is_symlink() and (dest / MAIN).read_text() == old_binary(MAIN)
    assert not list(dest.glob("*.bak.*")) and restarts(env) == []
    (dest / "svc-b").unlink()
    (dest / "svc-b").mkdir()
    result = run(*deploy_args(bundle, dest, "--binaries", "svc-b", "--stamp", "t1"), env=env)
    assert result.returncode == 3 and "not a regular file" in result.stderr


def test_deploy_probe_failure_points_to_rollback(tmp_path):
    bundle, dest, env, token = scenario(tmp_path)
    result = run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--probe", PROBE_URL,
                              "--token-file", str(token), "--stamp", "t5"), env={**env, "CURL_EXIT": "1"})
    output = result.stdout + result.stderr
    assert result.returncode == 5
    assert f"rollback --stamp t5 --dest-dir {dest}" in output
    assert restarts(env) == ["svc-a.service"]
    assert (dest / MAIN).read_bytes() == (bundle / "bin" / MAIN).read_bytes()
    assert TOKEN not in output


def test_deploy_restart_failure_points_to_rollback(tmp_path):
    bundle, dest, env, token = scenario(tmp_path, active=False)
    result = run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--stamp", "t4"), env=env)
    assert result.returncode == 4 and "rollback --stamp t4" in result.stderr
    assert (dest / f"{MAIN}.bak.t4").exists()


def test_rollback_restores_backups_and_rejects_unknown_stamp(tmp_path):
    bundle, dest, env, token = scenario(tmp_path)
    assert run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--stamp", "t7"), env=env).returncode == 0
    assert (dest / MAIN).read_bytes() != old_binary(MAIN).encode()
    result = run("rollback", "--stamp", "t7", "--dest-dir", str(dest), env=env)
    assert result.returncode == 0, result.stderr
    assert (dest / MAIN).read_text() == old_binary(MAIN)
    assert (dest / "svc-b").read_text() == old_binary("svc-b")
    assert restarts(env) == ["svc-a.service", "svc-a.service"]  # deploy, then rollback read the record
    result = run("rollback", "--stamp", "unknown", "--dest-dir", str(dest), env=env)
    assert result.returncode == 1 and "no backup" in result.stderr
    result = run("rollback", "--stamp", "a/b", "--dest-dir", str(dest), env=env)
    assert result.returncode == 1 and "invalid --stamp" in result.stderr


def test_list_prints_records_with_rollback_command(tmp_path):
    bundle, dest, env, token = scenario(tmp_path)
    assert run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--stamp", "t8"), env=env).returncode == 0
    assert run(*deploy_args(bundle, dest), env=env).returncode == 0  # default stamp, default binary
    result = run("list", "--dest-dir", str(dest), env=env)
    assert result.returncode == 0, result.stderr
    lines = result.stdout.strip().splitlines()
    assert len(lines) == 2
    t8 = next(line for line in lines if line.startswith("t8 "))
    assert f"commit={COMMIT}" in t8 and f"binaries={MAIN}" in t8 and "units=svc-a.service" in t8
    assert f"rollback --stamp t8 --dest-dir {dest} --unit svc-a.service" in t8
    default_line = next(line for line in lines if not line.startswith("t8 "))
    stamp = default_line.split(" ")[0]
    assert stamp.isdigit() and (dest / f"{MAIN}.bak.{stamp}").exists()


def test_deploy_with_data_dir_snapshots_after_stop_before_start(tmp_path):
    bundle, dest, env, _ = scenario(tmp_path)
    data = make_data_dir(tmp_path)
    snapshot = tmp_path / "data.pre-deploy-t1"
    env = {**env, "SYSTEMCTL_STATE_FILE": str(snapshot / "marker")}  # does the snapshot exist when systemctl runs?
    result = run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--data-dir", str(data), "--stamp", "t1"), env=env)
    output = result.stdout + result.stderr
    assert result.returncode == 0, output
    assert snapshot.is_dir() and (snapshot / "marker").read_text() == "old\n"
    record = json.loads((dest / ".opencoder-local-deploy-t1.json").read_text())
    assert record["data_snapshots"] == {str(data): str(snapshot)}
    calls = systemctl_calls(env)
    assert [call[0] for call in calls] == ["show", "stop", "start", "is-active"], calls  # no restart
    assert calls[0] == ["show", "-p", "Transient", "--value", "svc-a.service", "state:missing"], calls  # transient check
    assert calls[1] == ["stop", "svc-a.service", "state:missing"], calls  # stop: no snapshot yet
    assert calls[2] == ["start", "svc-a.service", "state:old"], calls  # start: snapshot taken
    assert "data snapshots: " + str(snapshot) in result.stdout
    listing = run("list", "--dest-dir", str(dest), env=env)
    assert listing.returncode == 0 and "data-snapshots=1 " in listing.stdout


def test_deploy_with_data_dir_requires_unit(tmp_path):
    bundle, dest, env, _ = scenario(tmp_path)
    data = make_data_dir(tmp_path)
    before = (dest / MAIN).read_bytes()
    result = run(*deploy_args(bundle, dest, "--data-dir", str(data), "--stamp", "t1"), env=env)
    assert result.returncode == 1 and "--data-dir requires" in result.stderr
    assert (dest / MAIN).read_bytes() == before and not list(dest.glob("*.bak.*"))
    assert not list(tmp_path.glob("data.pre-deploy-*")) and log_lines(env, "SYSTEMCTL_LOG") == []


def test_deploy_refuses_existing_snapshot_before_any_mutation(tmp_path):
    bundle, dest, env, _ = scenario(tmp_path)
    data = make_data_dir(tmp_path)
    (tmp_path / "data.pre-deploy-t1").mkdir()
    before = (dest / MAIN).read_bytes()
    result = run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--data-dir", str(data), "--stamp", "t1"), env=env)
    assert result.returncode == 3 and "already exists" in result.stderr
    assert (dest / MAIN).read_bytes() == before and not list(dest.glob("*.bak.*"))
    assert log_lines(env, "SYSTEMCTL_LOG") == [] and (data / "marker").read_text() == "old\n"


def test_deploy_data_dir_with_no_restart_skips_snapshot(tmp_path):
    bundle, dest, env, _ = scenario(tmp_path)
    data = make_data_dir(tmp_path)
    result = run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--data-dir", str(data), "--stamp", "t1", "--no-restart"), env=env)
    output = result.stdout + result.stderr
    assert result.returncode == 0 and "data snapshots skipped" in output, output
    assert (dest / MAIN).read_bytes() == (bundle / "bin" / MAIN).read_bytes()
    assert not list(tmp_path.glob("data.pre-deploy-*")) and log_lines(env, "SYSTEMCTL_LOG") == []
    assert json.loads((dest / ".opencoder-local-deploy-t1.json").read_text())["data_snapshots"] == {}


def test_rollback_restores_data_snapshot_and_binaries(tmp_path):
    bundle, dest, env, _ = scenario(tmp_path)
    data = make_data_dir(tmp_path)
    snapshot = tmp_path / "data.pre-deploy-t1"
    aside = tmp_path / "data.rollback-aside-t1"
    result = run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--data-dir", str(data), "--stamp", "t1"), env=env)
    assert result.returncode == 0, result.stderr
    (data / "marker").write_text("new\n")  # the new release migrated the state on first start
    (data / "migrated.db").write_text("schema 42\n")
    env = {**env, "SYSTEMCTL_LOG": str(tmp_path / "rollback.log"), "SYSTEMCTL_STATE_FILE": str(data / "marker")}
    result = run("rollback", "--stamp", "t1", "--dest-dir", str(dest), env=env)
    assert result.returncode == 0, result.stdout + result.stderr
    assert (data / "marker").read_text() == "old\n" and not (data / "migrated.db").exists()
    assert (aside / "marker").read_text() == "new\n" and (aside / "migrated.db").exists()
    assert (snapshot / "marker").read_text() == "old\n" and not (snapshot / "migrated.db").exists()
    assert (dest / MAIN).read_text() == old_binary(MAIN) and (dest / "svc-b").read_text() == old_binary("svc-b")
    calls = systemctl_calls(env)
    assert [call[0] for call in calls] == ["show", "stop", "start", "is-active"], calls
    assert calls[1] == ["stop", "svc-a.service", "state:new"], calls  # stop: migrated state still live
    assert calls[2] == ["start", "svc-a.service", "state:old"], calls  # start: snapshot restored


def test_rollback_with_explicit_data_dir_but_no_snapshot(tmp_path):
    bundle, dest, env, _ = scenario(tmp_path)
    data = make_data_dir(tmp_path)
    assert run(*deploy_args(bundle, dest, "--unit", "svc-a.service", "--stamp", "t1"), env=env).returncode == 0
    installed = (dest / MAIN).read_bytes()
    env = {**env, "SYSTEMCTL_LOG": str(tmp_path / "rollback.log")}
    result = run("rollback", "--stamp", "t1", "--dest-dir", str(dest), "--data-dir", str(data), env=env)
    assert result.returncode == 1 and "no data snapshot" in result.stderr
    assert log_lines(env, "SYSTEMCTL_LOG") == [] and not list(tmp_path.glob("data.rollback-aside-*"))
    assert (dest / MAIN).read_bytes() == installed

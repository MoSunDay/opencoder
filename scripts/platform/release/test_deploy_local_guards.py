#!/usr/bin/env python3
"""Plan-phase guards of deploy-local.sh: a --data-dir on a mount point and a transient
(systemd-run) unit combined with --data-dir are refused before anything is touched;
a dry-run summary no longer claims probes ran. Stubs and helpers come from test_deploy_local."""

import json

import test_deploy_local as base

MAIN = base.MAIN
UNIT = "svc-a.service"


def untouched(dest, data):
    """No backup, no snapshot, no rollback-aside; the data dir content is unchanged."""
    assert not list(dest.glob("*.bak.*")) and not list(dest.parent.glob("data.pre-deploy-*"))
    assert not list(dest.parent.glob("data.rollback-aside-*"))
    assert (data / "marker").read_text() == "old\n"


def test_deploy_refuses_data_dir_on_a_mount_point_before_any_mutation(tmp_path):
    bundle, dest, env, _ = base.scenario(tmp_path)
    data = base.make_data_dir(tmp_path)
    before = (dest / MAIN).read_bytes()
    env = {**env, "MOUNTPOINT_DIRS": str(data)}
    result = base.run(*base.deploy_args(bundle, dest, "--unit", UNIT, "--data-dir", str(data), "--stamp", "t1"), env=env)
    output = result.stdout + result.stderr
    assert result.returncode == 3 and "mount point" in result.stderr, output
    assert (dest / MAIN).read_bytes() == before
    untouched(dest, data)
    assert base.log_lines(env, "SYSTEMCTL_LOG") == []  # refused in the plan phase: no unit touched
    assert base.log_lines(env, "MOUNTPOINT_LOG") == ["-q", str(data)]
    assert not list(dest.glob(".opencoder-local-deploy-*.json"))


def test_deploy_checks_every_data_dir_against_mount_points(tmp_path):
    bundle, dest, env, _ = base.scenario(tmp_path)
    first = base.make_data_dir(tmp_path)
    second = tmp_path / "data-2"
    second.mkdir()
    (second / "marker").write_text("old\n")
    env = {**env, "MOUNTPOINT_DIRS": str(second)}
    result = base.run(*base.deploy_args(bundle, dest, "--unit", UNIT, "--data-dir", str(first),
                                        "--data-dir", str(second), "--stamp", "t1"), env=env)
    assert result.returncode == 3 and str(second) in result.stderr and "mount point" in result.stderr, result.stderr
    untouched(dest, first)
    assert base.log_lines(env, "MOUNTPOINT_LOG") == ["-q", str(first), "-q", str(second)]


def test_rollback_refuses_data_dir_that_became_a_mount_point(tmp_path):
    bundle, dest, env, _ = base.scenario(tmp_path)
    data = base.make_data_dir(tmp_path)
    assert base.run(*base.deploy_args(bundle, dest, "--unit", UNIT, "--data-dir", str(data), "--stamp", "t1"), env=env).returncode == 0
    installed = (dest / MAIN).read_bytes()
    env = {**env, "SYSTEMCTL_LOG": str(tmp_path / "rollback.log"), "MOUNTPOINT_DIRS": str(data)}
    result = base.run("rollback", "--stamp", "t1", "--dest-dir", str(dest), env=env)
    output = result.stdout + result.stderr
    assert result.returncode == 3 and "mount point" in result.stderr, output
    assert (dest / MAIN).read_bytes() == installed  # still the new binary
    assert not list(tmp_path.glob("data.rollback-aside-*")) and (data / "marker").read_text() == "old\n"
    assert base.log_lines(env, "SYSTEMCTL_LOG") == []  # nothing stopped


def test_deploy_with_data_dir_refuses_transient_unit_before_any_mutation(tmp_path):
    bundle, dest, env, _ = base.scenario(tmp_path)
    data = base.make_data_dir(tmp_path)
    before = (dest / MAIN).read_bytes()
    env = {**env, "SYSTEMCTL_TRANSIENT_UNITS": UNIT}
    result = base.run(*base.deploy_args(bundle, dest, "--unit", UNIT, "--data-dir", str(data), "--stamp", "t1"), env=env)
    output = result.stdout + result.stderr
    assert result.returncode == 4 and "transient" in result.stderr and UNIT in result.stderr, output
    assert (dest / MAIN).read_bytes() == before
    untouched(dest, data)
    assert base.verbs(env) == ["show"]  # the only systemctl call: the Transient lookup
    assert not list(dest.glob(".opencoder-local-deploy-*.json"))


def test_deploy_with_data_dir_dry_run_reports_the_transient_refusal(tmp_path):
    bundle, dest, env, _ = base.scenario(tmp_path)
    data = base.make_data_dir(tmp_path)
    env = {**env, "SYSTEMCTL_TRANSIENT_UNITS": UNIT}
    args = base.deploy_args(bundle, dest, "--unit", UNIT, "--data-dir", str(data), "--stamp", "t1", "--dry-run")
    result = base.run(*args, env=env)
    assert result.returncode == 4 and "transient" in result.stderr, result.stdout + result.stderr
    untouched(dest, data)


def test_deploy_with_data_dir_and_no_restart_skips_the_transient_check(tmp_path):
    bundle, dest, env, _ = base.scenario(tmp_path)
    data = base.make_data_dir(tmp_path)
    env = {**env, "SYSTEMCTL_TRANSIENT_UNITS": UNIT}
    args = base.deploy_args(bundle, dest, "--unit", UNIT, "--data-dir", str(data), "--stamp", "t1", "--no-restart")
    result = base.run(*args, env=env)
    assert result.returncode == 0, result.stdout + result.stderr
    assert (dest / MAIN).read_bytes() == (bundle / "bin" / MAIN).read_bytes()
    assert base.log_lines(env, "SYSTEMCTL_LOG") == []  # units never stopped: no lookup, no stop/start
    assert json.loads((dest / ".opencoder-local-deploy-t1.json").read_text())["data_snapshots"] == {}


def test_deploy_without_data_dir_still_restarts_a_transient_unit(tmp_path):
    bundle, dest, env, _ = base.scenario(tmp_path)
    env = {**env, "SYSTEMCTL_TRANSIENT_UNITS": UNIT}
    result = base.run(*base.deploy_args(bundle, dest, "--unit", UNIT, "--stamp", "t1"), env=env)
    assert result.returncode == 0, result.stdout + result.stderr
    assert base.verbs(env) == ["restart", "is-active"]  # restart keeps a transient unit loaded


def test_rollback_with_data_snapshot_refuses_transient_unit_before_any_mutation(tmp_path):
    bundle, dest, env, _ = base.scenario(tmp_path)
    data = base.make_data_dir(tmp_path)
    assert base.run(*base.deploy_args(bundle, dest, "--unit", UNIT, "--data-dir", str(data), "--stamp", "t1"), env=env).returncode == 0
    installed = (dest / MAIN).read_bytes()
    env = {**env, "SYSTEMCTL_LOG": str(tmp_path / "rollback.log"), "SYSTEMCTL_TRANSIENT_UNITS": UNIT}
    result = base.run("rollback", "--stamp", "t1", "--dest-dir", str(dest), env=env)
    output = result.stdout + result.stderr
    assert result.returncode == 4 and "transient" in result.stderr, output
    assert (dest / MAIN).read_bytes() == installed
    assert not list(tmp_path.glob("data.rollback-aside-*"))
    assert base.verbs(env) == ["show"]


def test_dry_run_summary_says_probes_planned_not_ok(tmp_path):
    bundle, dest, env, token = base.scenario(tmp_path)
    result = base.run(*base.deploy_args(bundle, dest, "--unit", UNIT, "--probe", base.PROBE_URL,
                                        "--token-file", str(token), "--stamp", "t1", "--dry-run"), env=env)
    assert result.returncode == 0, result.stderr
    assert "probes planned: 1 (not run)" in result.stdout and "probes ok" not in result.stdout, result.stdout
    result = base.run(*base.deploy_args(bundle, dest, "--unit", UNIT, "--probe", base.PROBE_URL,
                                        "--token-file", str(token), "--stamp", "t2"), env=env)
    assert result.returncode == 0, result.stderr
    assert "probes ok: 1" in result.stdout and "probes planned" not in result.stdout, result.stdout

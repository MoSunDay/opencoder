#!/usr/bin/env python3
"""Hermetic tests for gc_target.sh (cargo target/ unit-dir garbage collection).

Run: python3 -m pytest scripts/maintenance/target_gc/test_gc_target.py -q

Every test builds a fake cargo target tree under tmp_path and runs the script as a
subprocess (``bash <script>``) with GC_FORCE=1 so the "cargo is running" guard never
skips the pass. No network, nothing outside tmp_path is written; the only test that
looks at the real repo runs with --dry-run.
"""

from __future__ import annotations

import os
import pathlib
import re
import shutil
import subprocess
import time

SCRIPT = pathlib.Path(__file__).resolve().parent / "gc_target.sh"
# scripts/maintenance/target_gc/gc_target.sh -> three levels up is the repo root.
REPO_ROOT = SCRIPT.parents[3]

STALE_AGE = 10 * 24 * 3600  # 10 days, far beyond the 48h default grace
HASH = "0123456789abcdef0123456789abcdef01234567"  # 40 hex chars, like a cargo unit hash


def run(*args: str, cwd: pathlib.Path, script: pathlib.Path = SCRIPT,
        env_extra: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    """Run the script from ``cwd`` with a clean GC_* environment and GC_FORCE=1."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GC_")}
    env["GC_FORCE"] = "1"
    if env_extra:
        env.update(env_extra)
    return subprocess.run(["bash", str(script), *args], cwd=str(cwd), env=env,
                          capture_output=True, text=True, check=False)


def write_file(path: pathlib.Path, *, stale: bool) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"unit\n")
    if stale:
        old = time.time() - STALE_AGE
        os.utime(path, (old, old))


def cargo_profile(target: pathlib.Path, name: str = "debug",
                  lock: str = ".cargo-lock") -> pathlib.Path:
    """<target>/<name> carrying one of cargo's lock markers."""
    profile = target / name
    profile.mkdir(parents=True, exist_ok=True)
    if lock:
        (profile / lock).write_bytes(b"")
    return profile


def build_unit(profile: pathlib.Path, pkg: str, digest: str, *, stale: bool) -> pathlib.Path:
    """Current cargo layout: build/<pkg>/<hash>/{fingerprint,out}."""
    unit = profile / "build" / pkg / digest
    for sub in ("fingerprint", "out"):
        write_file(unit / sub / "lib.rlib", stale=stale)
    return unit


def legacy_build_unit(profile: pathlib.Path, name: str, *, stale: bool) -> pathlib.Path:
    """Legacy layout: build/<pkg>-<hash>/{out,output}."""
    unit = profile / "build" / name
    for sub in ("out", "output"):
        write_file(unit / sub / "stamp", stale=stale)
    return unit


def incremental_unit(profile: pathlib.Path, crate: str, *, stale: bool) -> pathlib.Path:
    unit = profile / "incremental" / crate
    write_file(unit / "s" / "session" / "dep-graph.bin", stale=stale)
    return unit


def snapshot(root: pathlib.Path) -> list[str]:
    """Every file and dir under root as sorted relative paths."""
    return sorted(str(p.relative_to(root)) for p in root.rglob("*"))


def test_default_target_dir_is_repo_target(tmp_path):
    """No positional args -> TARGET_DIR is <repo>/target, derived from the script location."""
    default_target = REPO_ROOT / "target"
    proc = run("--dry-run", cwd=tmp_path)
    assert proc.returncode == 0, proc.stderr
    lines = proc.stdout.splitlines()
    if default_target.is_dir():
        assert f"gc_target: {default_target} (grace 48h, dry-run)" in lines
    else:  # fresh checkout without a build dir: must still resolve to the same path
        assert f"gc_target: skip {default_target} (not a directory)" in lines
    assert f"gc_target: skip {REPO_ROOT / 'scripts' / 'target'}" not in lines  # old ../.. bug


def test_default_target_dir_follows_script_location(tmp_path):
    """Regression for the ../.. vs ../../.. bug, hermetically: a copy of the script
    dropped into a fake repo tree must examine <fake_repo>/target when run with no args."""
    root = tmp_path.resolve()
    script = root / "repo" / "scripts" / "maintenance" / "target_gc" / "gc_target.sh"
    script.parent.mkdir(parents=True)
    shutil.copyfile(SCRIPT, script)
    target = root / "repo" / "target"
    stale = build_unit(cargo_profile(target), "pkg-a", HASH, stale=True)

    proc = run(cwd=root, script=script)

    assert proc.returncode == 0, proc.stderr
    assert f"gc_target: {target} (grace 48h)" in proc.stdout.splitlines()
    assert "  1/1 unit dirs removed;" in proc.stdout
    assert not stale.exists()


def test_removes_stale_units_and_keeps_everything_else(tmp_path):
    """Real run: stale build/incremental units go, fresh units stay, an emptied <pkg>
    dir is pruned, and a profile dir without cargo lock markers is never examined."""
    target = tmp_path / "target"
    profile = cargo_profile(target)
    stale_build = build_unit(profile, "pkg-a", HASH, stale=True)
    stale_incr = incremental_unit(profile, f"crate-{HASH}", stale=True)
    fresh_build = build_unit(profile, "pkg-b", "d" * 40, stale=False)
    fresh_incr = incremental_unit(profile, f"crate-{'e' * 40}", stale=False)
    # No lock marker -> not a cargo profile dir; its stale units must survive untouched.
    foreign = target / "other" / "debug"
    foreign_build = build_unit(foreign, "pkg-a", HASH, stale=True)
    foreign_incr = incremental_unit(foreign, f"crate-{HASH}", stale=True)

    proc = run("--grace", "48", str(target), cwd=tmp_path)

    assert proc.returncode == 0, proc.stderr
    assert not stale_build.exists()
    assert not stale_incr.exists()
    assert (fresh_build / "out" / "lib.rlib").is_file()
    assert (fresh_incr / "s" / "session" / "dep-graph.bin").is_file()
    assert (foreign_build / "out" / "lib.rlib").is_file()
    assert (foreign_incr / "s" / "session" / "dep-graph.bin").is_file()
    assert not (profile / "build" / "pkg-a").exists()  # emptied <pkg> dir pruned
    assert (profile / "build" / "pkg-b").is_dir()      # <pkg> dir with a live unit kept
    assert f"gc_target: {target} (grace 48h)" in proc.stdout.splitlines()
    assert re.search(r"^\s+debug\s+-2/4 unit dirs$", proc.stdout, re.M), proc.stdout
    assert "  2/4 unit dirs removed;" in proc.stdout
    assert proc.stderr == ""


def test_dry_run_lists_would_remove_and_touches_nothing(tmp_path):
    """--dry-run (and GC_DRY_RUN=1) only list candidates on stderr; the tree is intact."""
    target = tmp_path / "target"
    profile = cargo_profile(target)
    stale_build = build_unit(profile, "pkg-a", HASH, stale=True)
    stale_incr = incremental_unit(profile, f"crate-{HASH}", stale=True)
    before = snapshot(target)

    for args, extra in ((("--dry-run", str(target)), None), ((str(target),), {"GC_DRY_RUN": "1"})):
        proc = run(*args, cwd=tmp_path, env_extra=extra)

        assert proc.returncode == 0, proc.stderr
        assert f"gc_target: {target} (grace 48h, dry-run)" in proc.stdout.splitlines()
        assert f"  would remove {stale_build}" in proc.stderr.splitlines()
        assert f"  would remove {stale_incr}" in proc.stderr.splitlines()
        assert len(proc.stderr.splitlines()) == 2  # only the stale units are listed
        assert "  2/2 unit dirs removed;" in proc.stdout
        assert snapshot(target) == before


def test_usage_errors_exit_2_before_touching_anything(tmp_path):
    target = tmp_path / "target"
    stale = build_unit(cargo_profile(target), "pkg-a", HASH, stale=True)

    bad_grace = run("--grace", "x", str(target), cwd=tmp_path)
    assert bad_grace.returncode == 2
    assert "--grace needs a whole number of hours" in bad_grace.stderr

    dangling = run("--grace", cwd=tmp_path)
    assert dangling.returncode == 2
    assert "--grace needs a whole number of hours" in dangling.stderr

    unknown = run("--bogus", str(target), cwd=tmp_path)
    assert unknown.returncode == 2
    assert "unknown option --bogus" in unknown.stderr
    assert "Usage: gc_target.sh" in unknown.stderr
    assert unknown.stdout == ""

    assert stale.joinpath("out", "lib.rlib").is_file()
    assert stale.joinpath("fingerprint", "lib.rlib").is_file()


def test_help_and_missing_target_dir_are_not_errors(tmp_path):
    help_proc = run("--help", cwd=tmp_path)
    assert help_proc.returncode == 0
    assert "Usage: gc_target.sh" in help_proc.stdout

    missing = tmp_path / "does-not-exist"
    proc = run(str(missing), cwd=tmp_path)
    assert proc.returncode == 0
    assert proc.stdout.splitlines() == [f"gc_target: skip {missing} (not a directory)"]


def test_collects_legacy_layout_nested_profiles_and_empty_profiles(tmp_path):
    """Default grace: legacy build/<pkg>-<hash>/{out,output} and target/<triple>/<profile>
    are collected; a locked profile with no units is examined without harm."""
    target = tmp_path / "target"
    release = cargo_profile(target, "release", lock=".cargo-artifact-lock")
    legacy = legacy_build_unit(release, f"pkg-old-{HASH}", stale=True)
    nested = cargo_profile(target / "x86_64-unknown-linux-gnu", "debug", lock=".cargo-build-lock")
    nested_stale = build_unit(nested, "pkg-n", HASH, stale=True)
    nested_fresh = build_unit(nested, "pkg-f", "f" * 40, stale=False)
    empty = cargo_profile(target / "custom-profile", "release")  # locked, but no units

    proc = run(str(target), cwd=tmp_path)

    assert proc.returncode == 0, proc.stderr
    assert not legacy.exists()
    assert not nested_stale.exists()
    assert nested_fresh.joinpath("out", "lib.rlib").is_file()
    assert empty.is_dir()
    assert re.search(r"^\s+release\s+-1/1 unit dirs$", proc.stdout, re.M), proc.stdout
    assert re.search(r"^\s+x86_64-unknown-linux-gnu/debug\s+-1/2 unit dirs$", proc.stdout, re.M)
    assert "  2/3 unit dirs removed;" in proc.stdout

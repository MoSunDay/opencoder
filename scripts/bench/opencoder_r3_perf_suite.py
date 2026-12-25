#!/usr/bin/env python3
"""Pure-functional, stdlib-only Round 3 A/B benchmark suite for OpenCoder."""

from __future__ import annotations

import argparse
import datetime
import json
import os
import pathlib
import platform
import subprocess
import sys
import time
from typing import Any

BASELINE_CHUNK_WORKSPACE_RAW = 344_064

ALL_DIMENSIONS = (
    "fleet_and_conversation_stmt_cache",
    "brain_catalog_batch_and_cache",
    "ontology_directories_and_detail",
    "token_estimate_and_line_window",
    "spa_r3_reducer_and_bundle",
)

NODE_BUNDLE_CHECK_JS = r"""
const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');
const dist = process.argv[1];
const read = (name) => fs.readFileSync(path.join(dist, name));
const app = read('app.js');
const ws = read('chunk-workspace.js');
const detail = read('chunk-detail.js');
const ed = read('chunk-editor.js');
const appBr = zlib.brotliCompressSync(app).length;
const wsBr = zlib.brotliCompressSync(ws).length;
const detailBr = zlib.brotliCompressSync(detail).length;
const wsLower = ws.toString('utf8').toLowerCase();
const out = {
  app_js_raw_bytes: app.length,
  app_js_brotli_bytes: appBr,
  app_js_brotli_kib: Math.round((appBr / 1024) * 100) / 100,
  chunk_workspace_raw_bytes: ws.length,
  chunk_workspace_brotli_bytes: wsBr,
  chunk_workspace_contains_codemirror_or_lezer: wsLower.includes('codemirror') || wsLower.includes('lezer'),
  chunk_detail_raw_bytes: detail.length,
  chunk_detail_brotli_bytes: detailBr,
  chunk_editor_lazy_raw_bytes: ed.length,
};
console.log('BUNDLE_JSON:' + JSON.stringify(out));
"""


def repo_root() -> pathlib.Path:
    return pathlib.Path(__file__).resolve().parents[2]


def run_cmd(cmd: list[str], cwd: pathlib.Path) -> tuple[int, str, float]:
    t0 = time.perf_counter()
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    return proc.returncode, proc.stdout, round(time.perf_counter() - t0, 3)


def extract_tagged_json(output: str, tag: str) -> dict[str, Any]:
    for line in reversed(output.splitlines()):
        if tag in line:
            return json.loads(line.split(tag, 1)[1].strip())
    raise ValueError(f"Missing {tag} marker in command output:\n{output[-1200:]}")


def run_cargo_bench(
    root: pathlib.Path, mode: str, pkg: str, test_name: str
) -> tuple[bool, dict[str, Any], float, str]:
    cmd = ["cargo", "test", "-p", pkg]
    if mode == "release":
        cmd.append("--release")
    cmd.extend(["--test", test_name, "--", "--nocapture"])
    rc, out, secs = run_cmd(cmd, root)
    if rc != 0:
        return False, {"error": out[-1200:]}, secs, " ".join(cmd)
    try:
        data = extract_tagged_json(out, "BENCH_JSON:")
        return True, data, secs, " ".join(cmd)
    except Exception as exc:
        return False, {"error": str(exc)}, secs, " ".join(cmd)


def run_fleet_and_conversation(root: pathlib.Path, mode: str) -> dict[str, Any]:
    ok, data, secs, cmd = run_cargo_bench(
        root, mode, "opencoder-store", "fleet_and_conversation_perf"
    )
    return {
        "dimension": "fleet_and_conversation_stmt_cache",
        "ok": ok,
        "elapsed_s": secs,
        "command": cmd,
        "metrics": data,
    }


def run_brain_catalog(root: pathlib.Path, mode: str) -> dict[str, Any]:
    ok, data, secs, cmd = run_cargo_bench(
        root, mode, "opencoder-control", "brain_catalog_perf"
    )
    return {
        "dimension": "brain_catalog_batch_and_cache",
        "ok": ok,
        "elapsed_s": secs,
        "command": cmd,
        "metrics": data,
    }


def run_ontology_dirs_and_detail(root: pathlib.Path, mode: str) -> dict[str, Any]:
    ok, data, secs, cmd = run_cargo_bench(
        root, mode, "opencoder-ontology", "directories_and_detail_perf"
    )
    return {
        "dimension": "ontology_directories_and_detail",
        "ok": ok,
        "elapsed_s": secs,
        "command": cmd,
        "metrics": data,
    }


def run_token_and_line_window(root: pathlib.Path, mode: str) -> dict[str, Any]:
    ok1, d1, s1, c1 = run_cargo_bench(
        root, mode, "opencoder-llm", "token_estimate_perf"
    )
    ok2, d2, s2, c2 = run_cargo_bench(
        root, mode, "opencoder-session", "line_window_perf"
    )
    return {
        "dimension": "token_estimate_and_line_window",
        "ok": ok1 and ok2,
        "elapsed_s": round(s1 + s2, 3),
        "command": f"{c1} && {c2}",
        "metrics": {"token_estimate": d1, "line_window": d2},
    }


def run_spa_r3(root: pathlib.Path, _mode: str) -> dict[str, Any]:
    spa_dir = root / "crates/web/spa"
    cmd = ["npx", "vitest", "run", "--testTimeout=20000", "src/reduce/fastPath.test.js"]
    rc, out, s1 = run_cmd(cmd, spa_dir)
    if rc != 0:
        return {
            "dimension": "spa_r3_reducer_and_bundle",
            "ok": False,
            "elapsed_s": s1,
            "command": " ".join(cmd),
            "metrics": {"error": out[-1200:]},
        }
    bench = extract_tagged_json(out, "BENCH_JSON:")
    rc2, out2, s2 = run_cmd(
        ["node", "-e", NODE_BUNDLE_CHECK_JS, str(spa_dir / "dist/static")],
        spa_dir,
    )
    if rc2 != 0:
        return {
            "dimension": "spa_r3_reducer_and_bundle",
            "ok": False,
            "elapsed_s": round(s1 + s2, 3),
            "command": " ".join(cmd),
            "metrics": {"error": out2[-1200:]},
        }
    bundle = extract_tagged_json(out2, "BUNDLE_JSON:")
    ws_after = bundle["chunk_workspace_raw_bytes"]
    bundle["chunk_workspace_before_bytes"] = BASELINE_CHUNK_WORKSPACE_RAW
    bundle["chunk_workspace_reduction_pct"] = round(
        (1.0 - ws_after / BASELINE_CHUNK_WORKSPACE_RAW) * 100.0, 2
    )
    ok = (
        bundle["app_js_brotli_bytes"] < 200 * 1024
        and not bundle["chunk_workspace_contains_codemirror_or_lezer"]
    )
    return {
        "dimension": "spa_r3_reducer_and_bundle",
        "ok": ok,
        "elapsed_s": round(s1 + s2, 3),
        "command": " ".join(cmd),
        "metrics": {**bench, "bundle": bundle},
    }


RUNNERS = {
    "fleet_and_conversation_stmt_cache": run_fleet_and_conversation,
    "brain_catalog_batch_and_cache": run_brain_catalog,
    "ontology_directories_and_detail": run_ontology_dirs_and_detail,
    "token_estimate_and_line_window": run_token_and_line_window,
    "spa_r3_reducer_and_bundle": run_spa_r3,
}


def format_summary_row(res: dict[str, Any]) -> str:
    dim = res["dimension"]
    status = "PASS" if res["ok"] else "FAIL"
    m = res.get("metrics", {})
    if not res["ok"]:
        return f"| `{dim}` | {status} | - | - | {m.get('error', 'failed')[:80]} |"
    if dim == "fleet_and_conversation_stmt_cache":
        c = m["concurrent_16_reads"]
        return (
            f"| `{dim}` | {status} | {c['old_qps']} QPS / p99 {c['old_p99_ms']} ms "
            f"| **{c['new_qps']} QPS / p99 {c['new_p99_ms']} ms** "
            f"| **{c['qps_speedup']}x QPS / {c['p99_speedup']}x p99** |"
        )
    if dim == "brain_catalog_batch_and_cache":
        return (
            f"| `{dim}` | {status} | N+1 {m['legacy_n_plus_1_ms']} ms "
            f"| **冷批量 {m['cold_batch_ms']} ms / 暖缓存 {m['warm_cache_ms']} ms** "
            f"| **冷 {m['cold_batch_speedup']}x / 暖 {m['warm_cache_speedup']}x（Operators 稳态零写 {m['operators_steady_read_ms']} ms）** |"
        )
    if dim == "ontology_directories_and_detail":
        return (
            f"| `{dim}` | {status} | 目录 {m['dir_cold_ms']} ms / 详情 {m['detail_legacy_serial_ms']} ms "
            f"| **目录热200 {m['dir_warm_200_ms']} ms (304 {m['dir_304_ms']} ms) / 详情冷 {m['detail_cold_concurrent_ms']} ms (304 {m['detail_304_ms']} ms)** "
            f"| **目录 {m['dir_warm_speedup']}x / 详情冷 {m['detail_cold_speedup']}x / 304 {m['detail_304_speedup']}x** |"
        )
    if dim == "token_estimate_and_line_window":
        tk = m["token_estimate"]
        lw = m["line_window"]
        return (
            f"| `{dim}` | {status} | Token 混合 {tk['mixed_legacy_alloc_ms']} ms / 多图 {tk['vision_legacy_alloc_ms']} ms / 读窗 {lw['legacy_o_n2_ms']} ms "
            f"| **Token 混合 {tk['mixed_zero_alloc_ms']} ms / 多图 {tk['vision_zero_alloc_ms']} ms / 读窗 {lw['optimized_o_n_ms']} ms** "
            f"| **Token {tk['mixed_speedup']}x–{tk['vision_speedup']}x (0 堆分配) / 读窗 {lw['speedup']}x** |"
        )
    if dim == "spa_r3_reducer_and_bundle":
        st = m["streaming_1k_turns_2k_frames"]
        inc = m["incremental_turns_from_messages_1k_x_20"]
        bd = m["bundle"]
        return (
            f"| `{dim}` | {status} | 1k×2k 帧 {st['legacy_ms']} ms / 快照 {inc['legacy_ms']} ms / workspace 336 KB "
            f"| **帧 {st['fast_path_ms']} ms / 快照 {inc['memoized_ms']} ms / workspace {round(bd['chunk_workspace_raw_bytes']/1024, 2)} KB** "
            f"| **流式 {st['speedup']}x / 快照 {inc['speedup']}x / workspace -{bd['chunk_workspace_reduction_pct']}%（app.js br {bd['app_js_brotli_kib']} KiB）** |"
        )
    return f"| `{dim}` | {status} | - | - | - |"


def render_markdown(report: dict[str, Any]) -> str:
    lines = [
        "# OpenCoder Round 3 全栈 A/B 性能压测总表（`--mode " + report["mode"] + "`）",
        "",
        f"- **生成时间（UTC）**：`{report['generated_at_utc']}`",
        f"- **主机 / 平台**：`{report['host']}` (`{report['platform']}`)",
        f"- **通过率**：`{report['passed']}/{report['total']}`（`ok={report['ok']}`）",
        "",
        "| 压测维度 | 状态 | 优化前基线 | 优化后实测 | 提效倍数 / 收益 |",
        "| --- | :---: | --- | --- | --- |",
    ]
    for res in report["results"]:
        lines.append(format_summary_row(res))
    lines.append("")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description="OpenCoder Round 3 A/B benchmark suite")
    parser.add_argument("--mode", choices=("release", "debug"), default="release")
    parser.add_argument("--only", choices=ALL_DIMENSIONS, default=None)
    parser.add_argument("--json-out", type=pathlib.Path, default=None)
    parser.add_argument("--md-out", type=pathlib.Path, default=None)
    args = parser.parse_args()

    root = repo_root()
    dims = (args.only,) if args.only else ALL_DIMENSIONS
    results = [RUNNERS[d](root, args.mode) for d in dims]
    passed = sum(1 for r in results if r["ok"])
    report = {
        "suite": "opencoder_r3_perf_suite",
        "mode": args.mode,
        "generated_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "host": platform.node(),
        "platform": f"{platform.system()} {platform.machine()} (Python {platform.python_version()})",
        "passed": passed,
        "total": len(results),
        "ok": passed == len(results),
        "results": results,
    }
    md = render_markdown(report)
    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if args.md_out:
        args.md_out.parent.mkdir(parents=True, exist_ok=True)
        args.md_out.write_text(md + "\n", encoding="utf-8")
    print(md)
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())

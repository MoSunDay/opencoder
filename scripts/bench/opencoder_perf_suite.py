#!/usr/bin/env python3
"""Pure-functional, stdlib-only 8-dimension A/B benchmark suite for OpenCoder."""

from __future__ import annotations

import argparse
import datetime
import gzip
import json
import os
import pathlib
import platform
import shutil
import subprocess
import sys
import tempfile
import time
from typing import Any

BASELINE_SPA_SINGLE_RAW = 4_910_331
BASELINE_SPA_SINGLE_BR = 1_326_080

ALL_DIMENSIONS = (
    "overview_api",
    "sessions_batch",
    "turso_pool_stmt",
    "sse_push_scheduler",
    "search_and_read",
    "sse_decoder",
    "ebpf_l7_pool",
    "tui_and_spa",
)

SINGLE_SPECS: dict[str, tuple[str, tuple[str, ...], str, str]] = {
    "overview_api": (
        "opencoder-control",
        ("--test", "e2e"),
        "overview_cache_node04_scale_latency_and_size_metrics",
        "OPENCODER_BENCH_OUT",
    ),
    "sessions_batch": (
        "opencoder-control",
        ("--test", "e2e"),
        "sessions_batch_rpcs_lru_cache_legacy_fallback_and_bench",
        "OPENCODER_SESSIONS_BENCH_OUT",
    ),
    "turso_pool_stmt": (
        "opencoder-database",
        ("--test", "pool_stmt_perf"),
        "pool_16_thread_read_concurrency_stmt_cache_and_index_bench",
        "OPENCODER_BENCH_OUT",
    ),
    "sse_push_scheduler": (
        "opencoder-control",
        ("--test", "e2e"),
        "sse_push_wakeup_latency_and_scheduler_zero_idle_scans",
        "OPENCODER_SSE_SCHED_OUT",
    ),
    "sse_decoder": (
        "opencoder-llm",
        ("--test", "sse_decoder_perf"),
        "sse_decoder_8mb_1kb_chunks_benchmark",
        "OPENCODER_SSE_BENCH_OUT",
    ),
    "ebpf_l7_pool": (
        "opencoder-ebpf-net",
        ("--test", "l7_upstream_pool_perf"),
        "tls_loopback_500_requests_ab_benchmark",
        "OPENCODER_EBPF_POOL_OUT",
    ),
}


def fmt(val: Any, digits: int = 2) -> str:
    if isinstance(val, bool) or val is None:
        return str(val) if val is not None else "?"
    if isinstance(val, int):
        return f"{val:,}"
    if isinstance(val, float):
        return f"{val:.{digits}f}"
    return str(val)


def run_cargo_bench(
    repo_root: pathlib.Path,
    spec: tuple[str, tuple[str, ...], str, str],
    profile: str,
    scratch: pathlib.Path,
    tag: str,
) -> dict[str, Any]:
    pkg, target_args, test_name, env_var = spec
    cmd = ["cargo", "test", "-p", pkg]
    if profile == "release":
        cmd.append("--release")
    cmd.extend([*target_args, test_name, "--", "--nocapture"])
    out_file = scratch / f"{tag}.json"
    env = dict(os.environ, **{env_var: str(out_file)})
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, cwd=str(repo_root), env=env, capture_output=True, text=True)
    elapsed_s = round(time.perf_counter() - t0, 3)
    if proc.returncode != 0:
        return {"ok": False, "elapsed_s": elapsed_s, "error": (proc.stderr or proc.stdout)[-1000:]}
    if not out_file.is_file():
        return {"ok": False, "elapsed_s": elapsed_s, "error": f"missing output {out_file}"}
    return {"ok": True, "elapsed_s": elapsed_s, "metrics": json.loads(out_file.read_text("utf-8"))}


def brotli_size_bytes(file_path: pathlib.Path) -> int | None:
    node = shutil.which("node")
    if not node:
        return None
    js = (
        "const z=require('zlib'),fs=require('fs');"
        f"console.log(z.brotliCompressSync(fs.readFileSync({json.dumps(str(file_path))})).length);"
    )
    proc = subprocess.run([node, "-e", js], capture_output=True, text=True)
    return int(proc.stdout.strip()) if proc.returncode == 0 and proc.stdout.strip().isdigit() else None


def measure_spa_bundle(repo_root: pathlib.Path) -> dict[str, Any]:
    dist_dir = repo_root / "crates" / "web" / "spa" / "dist"
    index_path, static_dir = dist_dir / "index.html", dist_dir / "static"
    if not index_path.is_file() or not static_dir.is_dir():
        return {"ok": False, "error": f"SPA dist not found at {dist_dir}"}
    html = index_path.read_text(encoding="utf-8")
    init_files, lazy_files = [], []
    for path in sorted(static_dir.glob("*.js")):
        if path.name == "download-sw.js":
            continue
        raw = path.read_bytes()
        item = {
            "file": path.name,
            "raw_bytes": len(raw),
            "gzip_bytes": len(gzip.compress(raw, compresslevel=6)),
            "br_bytes": brotli_size_bytes(path),
        }
        (init_files if path.name in html else lazy_files).append(item)
    init_raw = sum(x["raw_bytes"] for x in init_files)
    init_gz = sum(x["gzip_bytes"] for x in init_files)
    br_vals = [x["br_bytes"] for x in init_files if x["br_bytes"] is not None]
    init_br = sum(br_vals) if len(br_vals) == len(init_files) and br_vals else init_gz
    return {
        "ok": bool(init_files),
        "initial_js_files": [x["file"] for x in init_files],
        "initial_js_raw_bytes": init_raw,
        "initial_js_gzip_bytes": init_gz,
        "initial_js_br_bytes": init_br,
        "initial_js_br_kib": round(init_br / 1024.0, 2),
        "lazy_chunk_count": len(lazy_files),
        "reduction_vs_baseline_raw": round(BASELINE_SPA_SINGLE_RAW / max(init_br, 1), 2),
        "reduction_vs_baseline_br": round(BASELINE_SPA_SINGLE_BR / max(init_br, 1), 2),
    }


def run_dimension(name: str, repo_root: pathlib.Path, profile: str, scratch: pathlib.Path) -> dict[str, Any]:
    if name in SINGLE_SPECS:
        return run_cargo_bench(repo_root, SINGLE_SPECS[name], profile, scratch, name)
    if name == "search_and_read":
        s_res = run_cargo_bench(
            repo_root,
            ("opencoder-session", ("--lib",), "parallel_search_10k_files_benchmark", "OPENCODER_SEARCH_BENCH_OUT"),
            profile, scratch, "search",
        )
        r_res = run_cargo_bench(
            repo_root,
            ("opencoder-session", ("--test", "read_stream_perf"), "streaming_read_100mb_speedup_and_equivalence", "OPENCODER_READ_BENCH_OUT"),
            profile, scratch, "read",
        )
        ok = bool(s_res.get("ok") and r_res.get("ok"))
        return {
            "ok": ok,
            "elapsed_s": round(s_res.get("elapsed_s", 0.0) + r_res.get("elapsed_s", 0.0), 3),
            "metrics": {"search": s_res.get("metrics", {}), "read": r_res.get("metrics", {})},
            **({} if ok else {"error": f"search={s_res.get('error')} read={r_res.get('error')}"}),
        }
    if name == "tui_and_spa":
        t_res = run_cargo_bench(
            repo_root,
            ("opencoder-tui", ("--test", "viewport_incremental_perf"), "streaming_2000_blocks_500_updates_equivalence_and_benchmark", "OPENCODER_TUI_VIEWPORT_OUT"),
            profile, scratch, "tui",
        )
        spa = measure_spa_bundle(repo_root)
        ok = bool(t_res.get("ok") and spa.get("ok"))
        return {
            "ok": ok,
            "elapsed_s": t_res.get("elapsed_s", 0.0),
            "metrics": {"tui": t_res.get("metrics", {}), "spa": spa},
            **({} if ok else {"error": f"tui={t_res.get('error')} spa={spa.get('error')}"}),
        }
    return {"ok": False, "error": f"unknown dimension: {name}"}


def summarize_dimension(name: str, result: dict[str, Any]) -> tuple[str, str, str]:
    if not result.get("ok"):
        return ("N/A", "FAIL", "0x")
    m = result.get("metrics", {})
    if name == "overview_api":
        return (
            f"full={fmt(m.get('full_json_bytes'), 0)}B ({fmt(m.get('node04_baseline_ms'), 0)}ms)",
            f"warm={fmt(m.get('warm_summary_cache_hit_ms'))}ms, 304={fmt(m.get('summary_304_ms'))}ms, gz={fmt(m.get('summary_gzip_bytes'), 0)}B",
            f"{fmt(m.get('speedup_warm_summary_vs_baseline'), 1)}x warm / {fmt(m.get('speedup_304_vs_baseline'), 1)}x 304 / {fmt(m.get('payload_reduction_gzip'), 0)}x size",
        )
    if name == "sessions_batch":
        leg, cold, warm = m.get("legacy_n_plus_1", {}), m.get("batch_summaries_cold", {}), m.get("lru_cache_warm", {})
        return (
            f"{leg.get('single_rpcs', 200)} RPCs ({fmt(leg.get('latency_ms'), 1)}ms)",
            f"{cold.get('batch_rpcs', 1)} RPC ({fmt(cold.get('latency_ms'), 1)}ms) -> {warm.get('batch_rpcs', 0)} warm ({fmt(warm.get('avg_latency_ms'), 1)}ms)",
            f"{fmt(cold.get('rpc_reduction_factor'), 0)}x RPC / {fmt(warm.get('speedup_vs_legacy'), 1)}x lat",
        )
    if name == "turso_pool_stmt":
        idx = m.get("indexed_16thread_workload", {})
        base, opt = idx.get("baseline_4lane_uncached", {}), idx.get("optimized_16lane_cached_indexed", {})
        return (
            f"{fmt(base.get('qps'), 0)} QPS (p99 {fmt(base.get('p99_ms'))}ms)",
            f"{fmt(opt.get('qps'), 0)} QPS (p99 {fmt(opt.get('p99_ms'))}ms)",
            f"{fmt(idx.get('qps_speedup'), 1)}x QPS / {fmt(idx.get('p99_reduction'), 1)}x p99",
        )
    if name == "sse_push_scheduler":
        sse, sch = m.get("sse_push_wakeup", {}), m.get("scheduler_event_driven", {})
        return (
            "300-1000ms poll + 1s scan",
            f"p50={fmt(sse.get('p50_ms'))}ms, p99={fmt(sse.get('p99_ms'))}ms, idle={sch.get('idle_scan_delta', 0)}",
            f"{fmt(sse.get('speedup_vs_300ms_floor'), 1)}x (vs 650ms {fmt(sse.get('speedup_vs_650ms_mid'), 1)}x)",
        )
    if name == "search_and_read":
        s, r1, mem = m.get("search", {}), m.get("read", {}).get("offset_1_limit_200", {}), m.get("read", {}).get("memory", {})
        return (
            f"search={fmt(s.get('serial_1_thread_ms'), 1)}ms; read={fmt(r1.get('baseline_ms'), 1)}ms",
            f"search={fmt(s.get('parallel_walk_ms'), 1)}ms; read={fmt(r1.get('streaming_simd_ms'), 2)}ms",
            f"search {fmt(s.get('speedup'), 1)}x / read {fmt(r1.get('speedup'), 1)}x / RAM {fmt(mem.get('memory_reduction_factor'), 0)}x",
        )
    if name == "sse_decoder":
        d = m.get("direct_512kb_comparison", {})
        return (
            f"512KB O(N^2)={fmt(d.get('legacy_quadratic_ms'), 1)}ms",
            f"512KB={fmt(d.get('optimized_linear_ms'), 2)}ms; 8MB={fmt(m.get('optimized_8mb_ms'), 2)}ms",
            f"{fmt(d.get('direct_speedup'), 1)}x (8MB {fmt(m.get('speedup_8mb'), 0)}x)",
        )
    if name == "ebpf_l7_pool":
        return (
            f"{fmt(m.get('before_full_tls_ms'), 1)}ms ({m.get('before_upstream_accepts', 500)} accepts)",
            f"{fmt(m.get('after_pooled_ms'), 1)}ms ({m.get('after_upstream_accepts', 1)} accept, {fmt(m.get('after_pooled_qps'), 0)} QPS)",
            f"{fmt(m.get('speedup_vs_full_tls'), 2)}x (500x handshakes)",
        )
    if name == "tui_and_spa":
        t, sp = m.get("tui", {}), m.get("spa", {})
        return (
            f"TUI={fmt(t.get('before_per_refresh_ms'), 2)}ms; SPA=4.7MB",
            f"TUI={fmt(t.get('after_per_refresh_ms'), 3)}ms; SPA={fmt(sp.get('initial_js_br_kib'), 1)}KiB br",
            f"TUI {fmt(t.get('speedup'), 1)}x / SPA {fmt(sp.get('reduction_vs_baseline_raw'), 1)}x",
        )
    return ("-", "-", "-")


def render_markdown(report: dict[str, Any], baseline: dict[str, Any] | None = None) -> str:
    rows = [
        "# OpenCoder 8-Dimension A/B Performance Report",
        "",
        f"- **Generated (UTC)**: `{report['generated_at']}`",
        f"- **Mode / Profile**: `{report['mode']}` / `{report['profile']}`",
        f"- **Host**: `{report['host']['machine']}` ({report['host']['cpu_count']} CPUs)",
        f"- **Passed Dimensions**: `{report['passed_count']}/{report['total_count']}`",
        "",
        "| # | Dimension | Status | Baseline / Before | Optimized / After | Gain | Elapsed |",
        "| - | --------- | ------ | ----------------- | ----------------- | ---- | ------- |",
    ]
    for idx, (name, entry) in enumerate(report["dimensions"].items(), start=1):
        before, after, gain = summarize_dimension(name, entry)
        if baseline and name in baseline.get("dimensions", {}):
            _, base_after, _ = summarize_dimension(name, baseline["dimensions"][name])
            before = f"baseline: {base_after}"
        status = "PASS" if entry.get("ok") else "FAIL"
        rows.append(f"| {idx} | `{name}` | **{status}** | {before} | {after} | **{gain}** | {entry.get('elapsed_s', 0)}s |")
    rows.append("")
    return "\n".join(rows)


def parse_args(argv: list[str]) -> argparse.Namespace:
    p = argparse.ArgumentParser(description="OpenCoder 8-dimension A/B benchmark suite")
    p.add_argument("--mode", choices=("smoke", "release"), default="smoke")
    p.add_argument("--profile", choices=("debug", "release"), default=None)
    p.add_argument("--out", default="/tmp/opencoder_bench_report.json")
    p.add_argument("--md-out", default=None)
    p.add_argument("--baseline", default=None)
    p.add_argument("--after", default=None)
    p.add_argument("--only", default=None)
    p.add_argument("--repo-root", default=None)
    return p.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    repo_root = pathlib.Path(args.repo_root).resolve() if args.repo_root else pathlib.Path(__file__).resolve().parents[2]
    profile = args.profile or ("release" if args.mode == "release" else "debug")
    baseline_data = json.loads(pathlib.Path(args.baseline).read_text("utf-8")) if args.baseline else None

    if args.after:
        report = json.loads(pathlib.Path(args.after).read_text("utf-8"))
    else:
        selected = tuple(d.strip() for d in args.only.split(",") if d.strip()) if args.only else ALL_DIMENSIONS
        dims: dict[str, Any] = {}
        with tempfile.TemporaryDirectory(prefix="opencoder-perf-") as tmp:
            scratch = pathlib.Path(tmp)
            for name in selected:
                print(f"[bench] running {name} ({profile})...", file=sys.stderr, flush=True)
                dims[name] = run_dimension(name, repo_root, profile, scratch)
                print(f"[bench] {name}: {'PASS' if dims[name].get('ok') else 'FAIL'} ({dims[name].get('elapsed_s', 0)}s)", file=sys.stderr, flush=True)
        report = {
            "generated_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "mode": args.mode,
            "profile": profile,
            "host": {"system": platform.system(), "machine": platform.machine(), "cpu_count": os.cpu_count()},
            "passed_count": sum(1 for v in dims.values() if v.get("ok")),
            "total_count": len(dims),
            "dimensions": dims,
        }

    out_path = pathlib.Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    md_path = pathlib.Path(args.md_out) if args.md_out else out_path.with_suffix(".md")
    md_text = render_markdown(report, baseline=baseline_data)
    md_path.write_text(md_text, encoding="utf-8")
    print(md_text)
    return 0 if report["passed_count"] == report["total_count"] else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

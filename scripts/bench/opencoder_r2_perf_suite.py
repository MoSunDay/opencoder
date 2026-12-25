#!/usr/bin/env python3
"""Pure-functional, stdlib-only Round 2 A/B benchmark suite for OpenCoder."""

from __future__ import annotations

import argparse
import datetime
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

BASELINE_CHUNK_DETAIL_RAW = 740_713

ALL_DIMENSIONS = (
    "project_point_lookup",
    "tag_reconcile",
    "ontology_snapshot_cache",
    "ontology_db_and_graph",
    "tui_markdown_cache",
    "spa_r2_render_and_detail",
)

BENCH_JSON_SPECS: dict[str, tuple[str, str, str]] = {
    "project_point_lookup": (
        "opencoder-store",
        "project_point_lookup_perf",
        "point_lookup_equivalence_plan_and_ab_speedup",
    ),
    "tag_reconcile": (
        "opencoder-store",
        "tag_reconcile_perf",
        "tag_reconcile_equivalence_and_ab_speedup",
    ),
    "ontology_snapshot_cache": (
        "opencoder-control",
        "ontology_snapshot_cache_perf",
        "snapshot_cache_hits_and_invalidation_ab_benchmark",
    ),
    "ontology_db": (
        "opencoder-ontology",
        "db_perf",
        "ontology_db_statement_cache_pushdown_and_16_reader_ab_bench",
    ),
    "ontology_graph": (
        "opencoder-ontology",
        "graph_cache_perf",
        "graph_cache_etag_invalidation_and_ab_benchmark",
    ),
}

SPA_BENCH_JS = r"""
import fs from 'node:fs';
import zlib from 'node:zlib';
import { performance } from 'node:perf_hooks';
import { JSDOM } from 'jsdom';
import { marked } from 'marked';
import { clearMarkdownCache, markdownRows, rowText } from './src/transcript/markdown.js';
import { clearTaskSummaryCache, taskSummary, taskSummaryUncached } from './src/project/board/summary.js';

const doc = new JSDOM('<!doctype html><html><body></body></html>').window.document;
const RULE = '─'.repeat(19);
const span = (text, style = {}) => ({ text, ...style });
function legacyDecoded(text) {
  const el = doc.createElement('textarea');
  el.innerHTML = String(text).replace(/</g, '&lt;');
  return el.value;
}
function legacyInline(tokens, style = {}) {
  return (tokens || []).flatMap((t) => {
    if (t.type === 'strong') return legacyInline(t.tokens, { ...style, bold: true });
    if (t.type === 'em') return legacyInline(t.tokens, { ...style, italic: true });
    if (t.type === 'del') return legacyInline(t.tokens, { ...style, strike: true });
    if (t.type === 'codespan') return [span('`' + legacyDecoded(t.text) + '`', { ...style, code: true })];
    if (t.type === 'link') return [span('[', style), ...legacyInline(t.tokens, { ...style, link: true }), span(']', style)];
    if (t.type === 'image') return [span(legacyDecoded(t.text || ''), style)];
    if (t.type === 'br') return [span('\n', style)];
    if (t.type === 'html') return [];
    return t.tokens ? legacyInline(t.tokens, style) : [span(legacyDecoded(t.text || ''), style)];
  });
}
function legacyLines(spans) {
  const rows = [[]];
  for (const p of spans) p.text.split('\n').forEach((tx, i) => { if (i) rows.push([]); if (tx) rows[rows.length - 1].push({ ...p, text: tx }); });
  return rows;
}
function legacyBlocks(tokens, depth = 0, style = {}) {
  return (tokens || []).flatMap((t) => {
    if (t.type === 'heading') return [...legacyLines(legacyInline(t.tokens, { ...style, heading: t.depth, bold: true })), []];
    if (t.type === 'paragraph') return [...legacyLines(legacyInline(t.tokens, style)), []];
    if (t.type === 'text') return legacyLines(legacyInline(t.tokens || [t], style));
    if (t.type === 'hr') return [[span(RULE, { muted: true })]];
    if (t.type === 'list') return t.items.flatMap((it, idx) => {
      const r = legacyBlocks(it.tokens, depth + 1, style);
      if (!r.length) r.push([]);
      r[0] = [span('  '.repeat(depth) + (t.ordered ? `${idx + 1}. ` : '• '), style), ...r[0]];
      return r;
    });
    if (t.type === 'table') {
      const tr = (cs) => cs.flatMap((c, i) => [...(i ? [span(' │ ', { muted: true })] : []), ...legacyInline(c.tokens, style)]);
      return [tr(t.header), ...t.rows.map(tr), []];
    }
    return t.tokens ? legacyBlocks(t.tokens, depth, style) : [];
  });
}
function legacyMarkdownRows(text) {
  const rows = legacyBlocks(marked.lexer(String(text || ''), { gfm: true }));
  while (rows.length && !rowText(rows[rows.length - 1]).trim()) rows.pop();
  return rows;
}

const msgs = Array.from({ length: 120 }, (_, i) => [
  `## Step ${i} &mdash; Verification`,
  `Updated **module_${i}** &amp; \`cache_${i}\` with *zero-DOM* decoding (&lt;0.1ms) and [docs](https://example.com/${i}).`,
  `- Check **bold_${i}** and \`code_${i}\` &amp; &#39;quotes&#39;`,
  `| Key | Value |\n|---|---|\n| \`k_${i}\` | **ok &amp; fast** |`,
].join('\n\n'));

const t0 = performance.now();
for (const m of msgs) legacyMarkdownRows(m);
const legacyMdMs = performance.now() - t0;

clearMarkdownCache();
const t1 = performance.now();
for (const m of msgs) markdownRows(m);
const coldMdMs = performance.now() - t1;

const t2 = performance.now();
for (let r = 0; r < 20; r += 1) for (const m of msgs) markdownRows(m);
const warmMdMs = (performance.now() - t2) / 20;

const cards = Array.from({ length: 500 }, (_, i) => (
  i % 2 === 0
    ? `## 任务 ${i}\n\n- [x] **核心优化 ${i}** 与 \`metric_${i}\``
    : `任务 ${i}：完成全链路回归验证与性能对比分析，确认无回归。`
));
const t3 = performance.now();
for (const c of cards) taskSummaryUncached(c);
const uncachedSumMs = performance.now() - t3;

clearTaskSummaryCache();
for (const c of cards) taskSummary(c);
const t4 = performance.now();
for (let r = 0; r < 50; r += 1) for (const c of cards) taskSummary(c);
const warmSumMs = (performance.now() - t4) / 50;

const appBuf = fs.readFileSync('dist/static/app.js');
const detBuf = fs.readFileSync('dist/static/chunk-detail.js');
const br = (b) => zlib.brotliCompressSync(b, { params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 11 } }).length;
console.log(JSON.stringify({
  markdown_rows: {
    legacy_dom_ms: Number(legacyMdMs.toFixed(3)),
    zero_dom_cold_ms: Number(coldMdMs.toFixed(3)),
    zero_dom_cold_speedup: Number((legacyMdMs / Math.max(coldMdMs, 1e-6)).toFixed(2)),
    lru_warm_ms: Number(warmMdMs.toFixed(4)),
    lru_warm_speedup: Number((legacyMdMs / Math.max(warmMdMs, 1e-6)).toFixed(2)),
  },
  board_summary: {
    uncached_ms: Number(uncachedSumMs.toFixed(3)),
    lru_warm_ms: Number(warmSumMs.toFixed(4)),
    lru_warm_speedup: Number((uncachedSumMs / Math.max(warmSumMs, 1e-6)).toFixed(2)),
  },
  bundle: {
    app_js_raw_bytes: appBuf.length,
    app_js_brotli_bytes: br(appBuf),
    chunk_detail_before_raw_bytes: 740713,
    chunk_detail_after_raw_bytes: detBuf.length,
    chunk_detail_after_brotli_bytes: br(detBuf),
    chunk_detail_reduction_ratio: Number((740713 / detBuf.length).toFixed(2)),
    chunk_detail_has_xyflow_or_dagre: /xyflow|dagre|react-flow/.test(detBuf.toString('utf8')),
    total_static_js_chunks: fs.readdirSync('dist/static').filter((f) => f.endsWith('.js')).length,
  },
}));
"""


def fmt(val: Any, digits: int = 2) -> str:
    if isinstance(val, bool) or val is None:
        return str(val) if val is not None else "?"
    if isinstance(val, int):
        return f"{val:,}"
    if isinstance(val, float):
        return f"{val:.{digits}f}"
    return str(val)


def extract_bench_json(output: str) -> dict[str, Any] | None:
    for line in reversed(output.splitlines()):
        if "BENCH_JSON:" in line:
            return json.loads(line.split("BENCH_JSON:", 1)[1].strip())
    return None


def run_cargo_bench_json(
    repo_root: pathlib.Path,
    spec: tuple[str, str, str],
    profile: str,
) -> dict[str, Any]:
    pkg, test_bin, test_fn = spec
    cmd = ["cargo", "test", "-p", pkg]
    if profile == "release":
        cmd.append("--release")
    cmd.extend(["--test", test_bin, test_fn, "--", "--nocapture"])
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, cwd=str(repo_root), capture_output=True, text=True)
    elapsed_s = round(time.perf_counter() - t0, 3)
    combined = (proc.stdout or "") + "\n" + (proc.stderr or "")
    if proc.returncode != 0:
        return {"ok": False, "elapsed_s": elapsed_s, "error": combined[-1200:]}
    parsed = extract_bench_json(combined)
    if parsed is None:
        return {"ok": False, "elapsed_s": elapsed_s, "error": "missing BENCH_JSON marker"}
    return {"ok": True, "elapsed_s": elapsed_s, "metrics": parsed}


def run_tui_markdown_cache(
    repo_root: pathlib.Path,
    profile: str,
    scratch: pathlib.Path,
) -> dict[str, Any]:
    out_file = scratch / "tui_markdown_cache.json"
    cmd = ["cargo", "test", "-p", "opencoder-tui"]
    if profile == "release":
        cmd.append("--release")
    cmd.extend(["--test", "markdown_cache_perf", "bench_1000_message_replay_ab", "--", "--nocapture"])
    env = dict(os.environ, OPENCODER_TUI_MARKDOWN_CACHE_OUT=str(out_file))
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, cwd=str(repo_root), env=env, capture_output=True, text=True)
    elapsed_s = round(time.perf_counter() - t0, 3)
    if proc.returncode != 0 or not out_file.is_file():
        return {"ok": False, "elapsed_s": elapsed_s, "error": ((proc.stderr or "") + (proc.stdout or ""))[-1200:]}
    return {"ok": True, "elapsed_s": elapsed_s, "metrics": json.loads(out_file.read_text("utf-8"))}


def run_spa_r2_bench(repo_root: pathlib.Path) -> dict[str, Any]:
    node = shutil.which("node")
    if not node:
        return {"ok": False, "elapsed_s": 0.0, "error": "node binary not found"}
    spa_dir = repo_root / "crates" / "web" / "spa"
    t0 = time.perf_counter()
    proc = subprocess.run(
        [node, "--input-type=module"],
        input=SPA_BENCH_JS,
        cwd=str(spa_dir),
        capture_output=True,
        text=True,
    )
    elapsed_s = round(time.perf_counter() - t0, 3)
    if proc.returncode != 0:
        return {"ok": False, "elapsed_s": elapsed_s, "error": (proc.stderr or proc.stdout)[-1200:]}
    return {"ok": True, "elapsed_s": elapsed_s, "metrics": json.loads(proc.stdout.strip().splitlines()[-1])}


def run_dimension(name: str, repo_root: pathlib.Path, profile: str, scratch: pathlib.Path) -> dict[str, Any]:
    if name in BENCH_JSON_SPECS:
        return run_cargo_bench_json(repo_root, BENCH_JSON_SPECS[name], profile)
    if name == "ontology_db_and_graph":
        db = run_cargo_bench_json(repo_root, BENCH_JSON_SPECS["ontology_db"], profile)
        graph = run_cargo_bench_json(repo_root, BENCH_JSON_SPECS["ontology_graph"], profile)
        return {
            "ok": bool(db.get("ok") and graph.get("ok")),
            "elapsed_s": round(db.get("elapsed_s", 0.0) + graph.get("elapsed_s", 0.0), 3),
            "metrics": {"db": db.get("metrics"), "graph": graph.get("metrics")},
            **({"errors": {"db": db.get("error"), "graph": graph.get("error")}} if not (db.get("ok") and graph.get("ok")) else {}),
        }
    if name == "tui_markdown_cache":
        return run_tui_markdown_cache(repo_root, profile, scratch)
    if name == "spa_r2_render_and_detail":
        return run_spa_r2_bench(repo_root)
    return {"ok": False, "elapsed_s": 0.0, "error": f"unknown dimension: {name}"}


def summarize_row(name: str, entry: dict[str, Any]) -> tuple[str, str, str, str]:
    status = "PASS" if entry.get("ok") else "FAIL"
    m = entry.get("metrics") or {}
    if not entry.get("ok"):
        return name, status, "n/a", str(entry.get("error", ""))[:120]
    if name == "project_point_lookup":
        c, ini = m.get("combined", {}), m.get("initiative", {})
        return name, status, f"{fmt(c.get('speedup'))}x (init {fmt(ini.get('speedup'))}x)", f"{fmt(c.get('old_ms'), 3)}ms -> {fmt(c.get('new_ms'), 3)}ms"
    if name == "tag_reconcile":
        alg, e2e = m.get("reconcile_links_algorithm", {}), m.get("single_todo_tag_update_e2e", {})
        return name, status, f"alg {fmt(alg.get('speedup'))}x / e2e {fmt(e2e.get('speedup'))}x", f"e2e {fmt(e2e.get('old_ms'), 2)}ms -> {fmt(e2e.get('new_ms'), 3)}ms"
    if name == "ontology_snapshot_cache":
        return name, status, f"e2e {fmt(m.get('e2e_speedup'))}x / snap {fmt(m.get('snapshot_only_speedup'))}x", f"{fmt(m.get('cold_serial_ms'), 2)}ms -> {fmt(m.get('warm_e2e_ms'), 3)}ms"
    if name == "ontology_db_and_graph":
        db_c = (m.get("db") or {}).get("concurrent_16_reads", {})
        db_a = (m.get("db") or {}).get("anchored_relationships_indexed_union", {})
        gr = m.get("graph") or {}
        return name, status, f"QPS {fmt(db_c.get('qps_speedup'))}x / rel {fmt(db_a.get('speedup'))}x / graph {fmt(gr.get('warm_200_speedup'))}x (304 {fmt(gr.get('not_modified_304_speedup'))}x)", f"graph {fmt(gr.get('cold_full_load_ms'), 2)}ms -> 200 {fmt(gr.get('warm_200_local_bfs_ms'), 3)}ms / 304 {fmt(gr.get('not_modified_304_ms'), 3)}ms"
    if name == "tui_markdown_cache":
        return name, status, f"arc {fmt(m.get('speedup_arc'))}x / vec {fmt(m.get('speedup_vec'))}x", f"1k replay {fmt(m.get('uncached_ms'), 2)}ms -> arc {fmt(m.get('cached_arc_ms'), 3)}ms / vec {fmt(m.get('cached_vec_ms'), 3)}ms"
    if name == "spa_r2_render_and_detail":
        md, sm, b = m.get("markdown_rows", {}), m.get("board_summary", {}), m.get("bundle", {})
        return name, status, f"md {fmt(md.get('lru_warm_speedup'))}x / sum {fmt(sm.get('lru_warm_speedup'))}x / detail {fmt(b.get('chunk_detail_reduction_ratio'))}x", f"detail {fmt(b.get('chunk_detail_before_raw_bytes'))}B -> {fmt(b.get('chunk_detail_after_raw_bytes'))}B ({fmt(b.get('chunk_detail_after_brotli_bytes'))}B br)"
    return name, status, "-", "-"


def render_markdown(report: dict[str, Any]) -> str:
    lines = [
        "# OpenCoder Round 2 Performance A/B Benchmark Report",
        "",
        f"- Generated: `{report['generated_at']}`",
        f"- Profile: `{report['profile']}` | Passed: **{report['passed_count']}/{report['total_count']}**",
        f"- Host: `{report['host']['system']}/{report['host']['machine']}` ({report['host']['cpu_count']} CPUs)",
        "",
        "| Dimension | Status | Key Speedup / Ratio | Measured A/B |",
        "|---|---|---|---|",
    ]
    for name, entry in report["dimensions"].items():
        dim, st, sp, det = summarize_row(name, entry)
        lines.append(f"| `{dim}` | **{st}** | {sp} | {det} |")
    lines.append("")
    return "\n".join(lines)


def parse_args(argv: list[str]) -> argparse.Namespace:
    p = argparse.ArgumentParser(description="OpenCoder Round 2 A/B benchmark suite")
    p.add_argument("--mode", choices=("smoke", "release"), default="release")
    p.add_argument("--out", default="/tmp/opencoder_r2_bench_report.json")
    p.add_argument("--md-out", default=None)
    p.add_argument("--only", default=None)
    p.add_argument("--repo-root", default=None)
    return p.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    repo_root = pathlib.Path(args.repo_root).resolve() if args.repo_root else pathlib.Path(__file__).resolve().parents[2]
    profile = "release" if args.mode == "release" else "debug"
    selected = tuple(d.strip() for d in args.only.split(",") if d.strip()) if args.only else ALL_DIMENSIONS
    dims: dict[str, Any] = {}
    with tempfile.TemporaryDirectory(prefix="opencoder-r2-perf-") as tmp:
        scratch = pathlib.Path(tmp)
        for name in selected:
            print(f"[r2-bench] running {name} ({profile})...", file=sys.stderr, flush=True)
            dims[name] = run_dimension(name, repo_root, profile, scratch)
            print(f"[r2-bench] {name}: {'PASS' if dims[name].get('ok') else 'FAIL'} ({dims[name].get('elapsed_s', 0)}s)", file=sys.stderr, flush=True)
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
    md_text = render_markdown(report)
    md_path.write_text(md_text, encoding="utf-8")
    print(md_text)
    return 0 if report["passed_count"] == report["total_count"] else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

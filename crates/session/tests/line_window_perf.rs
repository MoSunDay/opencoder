//! Byte-for-byte equivalence & `--release` A/B benchmark for O(N) `render_window_slice`
//! vs legacy O(N^2) `estimate_tokens(&out)` loop (15-1).

use std::hint::black_box;
use std::time::Instant;

use opencoder_session::tools::line_window::{
    expand_tabs, render_window_slice, WindowMeta, MAX_TOKENS,
};
use serde_json::json;

const LINES: usize = 4_000;

fn legacy_estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    text.chars().count().div_ceil(4)
}

fn legacy_render_window_slice(
    window: &[&str],
    start: usize,
    requested_end: usize,
    total_lines: usize,
) -> (String, WindowMeta) {
    let mut out = String::new();
    let mut actual_end = start;
    for (i, line) in window.iter().enumerate() {
        let candidate = format!("{:>5}: {}\n", start + i + 1, expand_tabs(line));
        let prev_len = out.len();
        out.push_str(&candidate);
        if legacy_estimate_tokens(&out) > MAX_TOKENS {
            out.truncate(prev_len);
            break;
        }
        actual_end = start + i + 1;
    }
    let skipped = actual_end == start && start < requested_end;
    if skipped {
        actual_end = start + 1;
    }
    let lines_read = actual_end - start;
    let token_capped = actual_end < requested_end || skipped;
    if out.is_empty() {
        out.push_str("(empty)\n");
    }
    out.push('\n');
    if token_capped {
        let next = actual_end + 1;
        if skipped && next > total_lines {
            out.push_str(&format!(
                "[INCOMPLETE READ] line {} exceeded the token limit and was skipped; it was the last line, nothing follows to re-read.\n",
                start + 1
            ));
        } else if skipped {
            out.push_str(&format!(
                "[INCOMPLETE READ] line {} exceeded the token limit and was skipped; re-read with offset={} to continue.\n",
                start + 1, next
            ));
        } else {
            out.push_str(&format!(
                "[INCOMPLETE READ] output truncated at token limit; re-read with offset={} to continue.\n",
                next
            ));
        }
    }
    out.push_str("--- metadata ---\n");
    out.push_str(&format!("total_lines: {}\n", total_lines));
    out.push_str(&format!("offset: {}\n", start + 1));
    out.push_str(&format!("lines_read: {}\n", lines_read));
    (
        out,
        WindowMeta {
            total_lines,
            start,
            lines_read,
            token_capped,
            skipped,
        },
    )
}

#[test]
fn line_window_o_n_equivalence_and_ab_benchmark() {
    // 4,000 short mixed lines (ASCII + tabs + CJK) hitting the 5,000-token cap after ~1,300+ lines
    let owned: Vec<String> = (0..LINES)
        .map(|i| match i % 5 {
            0 => format!("\tlet v{i} = compute(x, y);"),
            1 => format!("// 注释行 {i}: 测试 UTF-8"),
            _ => format!("x{i}=1"),
        })
        .collect();
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();

    // 1. Exact byte-for-byte output & WindowMeta equivalence (capped, uncapped, oversized)
    let (old_out, old_meta) = legacy_render_window_slice(&refs, 0, LINES, LINES);
    let (new_out, new_meta) = render_window_slice(&refs, 0, LINES, LINES);
    assert_eq!(new_meta, old_meta);
    assert_eq!(new_out, old_out);
    assert!(new_meta.token_capped);

    let (old_small, old_small_m) = legacy_render_window_slice(&refs[..50], 0, 50, LINES);
    let (new_small, new_small_m) = render_window_slice(&refs[..50], 0, 50, LINES);
    assert_eq!(new_small_m, old_small_m);
    assert_eq!(new_small, old_small);

    let huge = "x".repeat(25_000);
    let huge_slice = [huge.as_str(), "tail"];
    assert_eq!(
        render_window_slice(&huge_slice, 0, 2, 2),
        legacy_render_window_slice(&huge_slice, 0, 2, 2)
    );

    // 2. --release A/B timing
    let old_iters: usize = if cfg!(debug_assertions) { 3 } else { 20 };
    let new_iters: usize = if cfg!(debug_assertions) { 20 } else { 400 };

    let t_old = Instant::now();
    for _ in 0..old_iters {
        let res = legacy_render_window_slice(black_box(&refs), 0, LINES, LINES);
        black_box(res.0.len());
    }
    let old_ms = t_old.elapsed().as_secs_f64() * 1000.0 / (old_iters as f64);

    let t_new = Instant::now();
    for _ in 0..new_iters {
        let res = render_window_slice(black_box(&refs), 0, LINES, LINES);
        black_box(res.0.len());
    }
    let new_ms = t_new.elapsed().as_secs_f64() * 1000.0 / (new_iters as f64);

    let speedup = old_ms / new_ms.max(1e-9);
    let bench = json!({
        "dataset": { "lines": LINES, "lines_read_before_cap": new_meta.lines_read },
        "legacy_o_n2_ms": (old_ms * 1000.0).round() / 1000.0,
        "optimized_o_n_ms": (new_ms * 10000.0).round() / 10000.0,
        "speedup": (speedup * 100.0).round() / 100.0,
    });
    println!("BENCH_JSON:{bench}");

    if !cfg!(debug_assertions) {
        assert!(
            speedup >= 20.0,
            "expected O(N) line_window speedup >= 20x, got {speedup:.2}x (old={old_ms:.3}ms new={new_ms:.4}ms)"
        );
    }
}

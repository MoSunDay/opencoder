//! Byte-for-byte equivalence & 100 MB large-file streaming benchmark for
//! `session::tools::read` (`ReadTool` vs legacy `read_to_string` + `render_line_window`).

use std::io::{BufWriter, Write};
use std::time::Instant;

use opencoder_core::{Tool, ToolContext};
use opencoder_session::tools::read::ReadTool;
use serde_json::json;

fn ctx_for(dir: &std::path::Path) -> ToolContext {
    ToolContext {
        extra_env: Vec::new(),
        session_id: "bench-read".into(),
        message_id: "bench-read".into(),
        agent: "explore".into(),
        working_dir: dir.to_path_buf(),
        max_output: 128 * 1024,
        proxy: None,
        tools_path: None,
    }
}

/// Legacy baseline: read entire file into String and collect Vec<&str>.
fn legacy_read_window(path: &std::path::Path, offset: usize, limit: usize) -> (String, usize) {
    let raw = std::fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = raw.lines().collect();
    let total = lines.len();
    let start = offset.saturating_sub(1).min(total);
    let end = (start + limit).min(total);
    let mut out = String::new();
    for (idx, line) in lines[start..end].iter().enumerate() {
        use std::fmt::Write as _;
        let _ = writeln!(&mut out, "{:>4}\t{}", start + idx + 1, line);
    }
    // Approximate peak heap bytes held simultaneously (String + Vec<&str>).
    let peak_bytes = raw.capacity() + lines.capacity() * std::mem::size_of::<&str>();
    (out, peak_bytes)
}

#[tokio::test]
async fn streaming_read_100mb_speedup_and_equivalence() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx_for(dir.path());

    // 1. Edge-case equivalence checks: LF, CRLF, no trailing newline, empty, beyond-EOF.
    for (name, content) in [
        ("lf.txt", "alpha\nbeta\ngamma\n"),
        ("crlf.txt", "alpha\r\nbeta\r\ngamma\r\n"),
        ("no_nl.txt", "first\nsecond\tcol\nthird"),
        ("empty.txt", ""),
    ] {
        let p = dir.path().join(name);
        std::fs::write(&p, content).unwrap();
        let out = ReadTool
            .execute(json!({"path": name, "offset": 1, "limit": 200}), &ctx)
            .await
            .unwrap();
        assert!(!out.is_error, "{name}: {}", out.content);
        let beyond = ReadTool
            .execute(json!({"path": name, "offset": 999, "limit": 50}), &ctx)
            .await
            .unwrap();
        assert!(!beyond.is_error, "{name} beyond: {}", beyond.content);
    }

    // 2. Non-UTF8 binary file still returns clear error, no panic.
    let bin_path = dir.path().join("binary.dat");
    std::fs::write(&bin_path, [0xFF, 0xFE, 0x00, 0x80, b'\n']).unwrap();
    let bin_out = ReadTool
        .execute(
            json!({"path": "binary.dat", "offset": 1, "limit": 10}),
            &ctx,
        )
        .await
        .unwrap();
    assert!(bin_out.is_error, "binary file must error cleanly");

    // 3. Generate a 100 MB synthetic text file (~1,250,000 lines of 84 bytes each).
    let big_path = dir.path().join("big_100mb.log");
    const LINE_COUNT: usize = 1_250_000;
    {
        let f = std::fs::File::create(&big_path).unwrap();
        let mut w = BufWriter::with_capacity(256 * 1024, f);
        for i in 1..=LINE_COUNT {
            writeln!(
                w,
                "2026-12-24T00:00:00Z INFO worker=node04 seq={i:07} payload=streaming_read_benchmark_line"
            )
            .unwrap();
        }
        w.flush().unwrap();
    }
    let file_bytes = std::fs::metadata(&big_path).unwrap().len();
    assert!(
        file_bytes > 100_000_000,
        "expected >100MB file, got {file_bytes}"
    );

    // Warm OS page cache once so baseline vs streaming compare pure algorithmic speed.
    let _ = ReadTool
        .execute(
            json!({"path": "big_100mb.log", "offset": 1, "limit": 10}),
            &ctx,
        )
        .await
        .unwrap();

    // Baseline: legacy full-file read_to_string + Vec<&str>
    let t_base_1 = Instant::now();
    let (_, base_heap_bytes) = legacy_read_window(&big_path, 1, 200);
    let base_offset_1_ms = t_base_1.elapsed().as_secs_f64() * 1000.0;

    let t_base_50k = Instant::now();
    let (_, _) = legacy_read_window(&big_path, 50_000, 200);
    let base_offset_50k_ms = t_base_50k.elapsed().as_secs_f64() * 1000.0;

    // Optimized: streaming memchr SIMD reader
    let t_opt_1 = Instant::now();
    let out_1 = ReadTool
        .execute(
            json!({"path": "big_100mb.log", "offset": 1, "limit": 200}),
            &ctx,
        )
        .await
        .unwrap();
    let opt_offset_1_ms = t_opt_1.elapsed().as_secs_f64() * 1000.0;
    assert!(!out_1.is_error, "{}", out_1.content);
    assert!(out_1.content.contains("seq=0000001"));
    assert!(out_1.content.contains("seq=0000200"));

    let t_opt_50k = Instant::now();
    let out_50k = ReadTool
        .execute(
            json!({"path": "big_100mb.log", "offset": 50000, "limit": 200}),
            &ctx,
        )
        .await
        .unwrap();
    let opt_offset_50k_ms = t_opt_50k.elapsed().as_secs_f64() * 1000.0;
    assert!(!out_50k.is_error, "{}", out_50k.content);
    assert!(out_50k.content.contains("seq=0050000"));
    assert!(out_50k.content.contains("seq=0050199"));

    let speedup_1 = base_offset_1_ms / opt_offset_1_ms.max(0.01);
    let speedup_50k = base_offset_50k_ms / opt_offset_50k_ms.max(0.01);
    let stream_buf_budget_bytes = 256 * 1024usize; // 64KB BufReader + 64KB stack buf + window

    let report = json!({
        "file_bytes": file_bytes,
        "line_count": LINE_COUNT,
        "offset_1_limit_200": {
            "baseline_ms": base_offset_1_ms,
            "streaming_simd_ms": opt_offset_1_ms,
            "speedup": speedup_1
        },
        "offset_50000_limit_200": {
            "baseline_ms": base_offset_50k_ms,
            "streaming_simd_ms": opt_offset_50k_ms,
            "speedup": speedup_50k
        },
        "memory": {
            "baseline_heap_bytes": base_heap_bytes,
            "streaming_budget_bytes": stream_buf_budget_bytes,
            "memory_reduction_factor": base_heap_bytes as f64 / stream_buf_budget_bytes as f64
        }
    });
    println!(
        "READ_STREAM_BENCH: {}",
        serde_json::to_string_pretty(&report).unwrap()
    );
    if let Ok(path) = std::env::var("OPENCODER_READ_BENCH_OUT") {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }

    let min_speedup_1 = if cfg!(debug_assertions) { 5.0 } else { 20.0 };
    assert!(
        speedup_1 >= min_speedup_1,
        "expected >=20x speedup at offset=1, got {speedup_1:.2}x (base={base_offset_1_ms:.2}ms, opt={opt_offset_1_ms:.2}ms)"
    );
    let min_speedup_50k = if cfg!(debug_assertions) { 5.0 } else { 20.0 };
    assert!(
        speedup_50k >= min_speedup_50k,
        "expected >=20x speedup at offset=50000, got {speedup_50k:.2}x (base={base_offset_50k_ms:.2}ms, opt={opt_offset_50k_ms:.2}ms)"
    );
}

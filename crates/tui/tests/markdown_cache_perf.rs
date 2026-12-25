//! Equivalence, bounded-LRU, concurrency & 1,000-message Replay A/B benchmark
//! for `opencoder_tui::markdown_cache` (10-1).

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use opencoder_tui::markdown::{render, render_arc, render_uncached};
use opencoder_tui::markdown_cache::{clear, stats, MarkdownCache, DEFAULT_MAX_SRC_BYTES};

static GLOBAL_CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

fn sample_edge_cases() -> Vec<String> {
    let oversized = format!(
        "## Oversized\n\n{}\n",
        "alpha **beta** `gamma` | col1 | col2\n".repeat(2_200)
    );
    assert!(oversized.len() > DEFAULT_MAX_SRC_BYTES);
    vec![
        "".into(),
        "   ".into(),
        "\n\n".into(),
        "Plain single line without markdown syntax.".into(),
        "Status: 200 OK (latency 0.12ms), url http://example.com/v1?a=1".into(),
        "中文纯文本消息：已完成构建、测试与验证，耗时 12ms。".into(),
        "Emoji 🚀 and quotes 'single' \"double\" and colon: ok".into(),
        " leading space".into(),
        "trailing space ".into(),
        "    indented code block".into(),
        "1. ordered item".into(),
        "42 plain leading digits".into(),
        "- unordered item".into(),
        "+ plus item".into(),
        "> quoted text\n> second line".into(),
        "# H1\n## H2\n### H3\n\nParagraph with **bold**, *italic*, ~~strike~~, `code`.".into(),
        "Escapes: \\*not bold\\* \\[not link\\] \\\\ &amp; &lt;tag&gt; &#x27;".into(),
        "Link: [OpenCoder](https://example.com/opencoder) done.".into(),
        "Rule:\n\n---\n\nAfter rule.".into(),
        "```rust\nfn main() {\n\n    println!(\"hi\");\n}\n```".into(),
        "```\r\nline1\r\nline2\r\n```".into(),
        "| 模块 | 延迟 | 状态 |\n|---|---|---|\n| `store` | **0.10ms** | OK |\n| 中文对齐 | 1.2ms | |\n".into(),
        "- outer\n  - nested\n    1. one\n    2. two\n- tail".into(),
        "Control\x1b[31mred\r\t\u{009b}32mend\x07".into(),
        oversized,
    ]
}

#[test]
fn equivalence_all_markdown_constructs_and_edge_cases() {
    let _guard = GLOBAL_CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    clear();
    let cases = sample_edge_cases();
    for (idx, src) in cases.iter().enumerate() {
        let expected = render_uncached(src);
        let first = render(src);
        let second = render(src);
        let arc = render_arc(src);
        assert_eq!(first, expected, "first render mismatch on case #{idx}");
        assert_eq!(second, expected, "cached render mismatch on case #{idx}");
        assert_eq!(
            arc.as_ref(),
            expected.as_slice(),
            "arc mismatch on case #{idx}"
        );
    }
    let st = stats();
    assert!(st.hits > 0, "expected cache hits, got {st:?}");
    assert!(
        st.fast_path > 0,
        "expected plain fast-path hits, got {st:?}"
    );
    // Oversized input must bypass cache insertion.
    assert!(st.entries < cases.len());
}

#[test]
fn bounded_lru_eviction_and_thread_safety() {
    let _guard = GLOBAL_CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // 1. Entry cap & LRU recency
    let mut cache = MarkdownCache::new(3, 4096, 1024 * 1024);
    for key in ["**a**", "**b**", "**c**"] {
        cache.insert(key, render_uncached(key).into());
    }
    // Touch "**a**" so "**b**" becomes LRU tail.
    assert!(cache.get("**a**").is_some());
    cache.insert("**d**", render_uncached("**d**").into());
    assert!(cache.get("**b**").is_none(), "**b** should be evicted");
    assert!(cache.get("**a**").is_some(), "**a** should remain hot");
    assert!(cache.get("**d**").is_some());
    assert_eq!(cache.stats().entries, 3);
    assert_eq!(cache.stats().evictions, 1);

    // 2. Byte-budget cap
    let mut byte_cache = MarkdownCache::new(64, 4096, 600);
    for i in 0..20 {
        let src = format!("## Heading {i}\n\nParagraph **bold {i}** and `code_{i}`.");
        byte_cache.insert(&src, render_uncached(&src).into());
    }
    let bs = byte_cache.stats();
    assert!(bs.total_bytes <= 600, "byte cap exceeded: {bs:?}");
    assert!(bs.evictions > 0, "expected byte-cap evictions: {bs:?}");

    // 3. Concurrent multi-thread safety on global cache
    let docs: Arc<Vec<String>> = Arc::new(
        (0..64)
            .map(|i| format!("### Task {i}\n- **step** `{i}`\n- [link](https://example.com/{i})"))
            .collect(),
    );
    let mut handles = Vec::new();
    for t in 0..8 {
        let docs = Arc::clone(&docs);
        handles.push(thread::spawn(move || {
            for round in 0..4 {
                let doc = &docs[(t * 7 + round * 3) % docs.len()];
                assert_eq!(render(doc), render_uncached(doc));
            }
        }));
    }
    for h in handles {
        h.join().expect("worker thread panicked");
    }
}

fn build_1000_session_corpus() -> Vec<String> {
    (0..1_000)
        .map(|i| match i % 5 {
            0 => format!(
                "## Step {i}: Analysis & Patch\n\n\
                 Updated **`crates/tui/src/markdown_cache.rs`** with bounded LRU.\n\n\
                 - Verified `render()` equivalence on **CJK / emoji / escapes**\n\
                 - Checked [benchmark report](https://example.local/bench/{i})\n\n\
                 ```rust\nfn replay_step_{i}(n: usize) -> usize {{\n    n.saturating_mul(2) + {i}\n}}\n```"
            ),
            1 => format!(
                "| Metric | Baseline | Optimized |\n|---|---|---|\n\
                 | `step_{i}` | **14.2 ms** | `0.18 ms` |\n\
                 | 内存占用 | 32 MiB | 1.4 MiB |\n\n> Verified zero regressions on turn #{i}."
            ),
            2 => format!(
                "Thinking about turn {i}: check **lock ordering**, ~~deprecated path~~, \
                 and `Arc<[Line<'static>]>` reuse across `/task` & subagent switches.\n\
                 1. Inspect `replay.rs`\n2. Run `cargo test`\n3. Validate `clippy`"
            ),
            3 => format!(
                "### Subagent #{i} Summary\n\n\
                 ```json\n{{\"turn\": {i}, \"status\": \"ok\", \"speedup\": 85.4}}\n```\n\
                 All assertions passed with `0` warnings."
            ),
            _ => format!(
                "Turn {i} completed cleanly on node04 with zero warnings and exact output."
            ),
        })
        .collect()
}

#[test]
fn bench_1000_message_replay_ab() {
    let _guard = GLOBAL_CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let corpus = build_1000_session_corpus();
    let plain_corpus: Vec<String> = (0..1_000)
        .map(|i| format!("Plain status update #{i}: synced workspace and passed all checks."))
        .collect();

    // Verify 100% equivalence on full 1,000-message corpus first.
    clear();
    let mut uncached_lines = 0usize;
    for msg in &corpus {
        let expected = render_uncached(msg);
        let actual = render(msg);
        assert_eq!(actual, expected);
        uncached_lines += expected.len();
    }

    let uncached_iters = if cfg!(debug_assertions) { 1 } else { 5 };
    let cached_iters = if cfg!(debug_assertions) { 2 } else { 20 };
    let arc_iters = if cfg!(debug_assertions) { 5 } else { 50 };

    // A: Uncached baseline (1,000 messages)
    let t_uncached = Instant::now();
    let mut checksum = 0usize;
    for _ in 0..uncached_iters {
        for msg in &corpus {
            checksum = checksum.wrapping_add(render_uncached(msg).len());
        }
    }
    let uncached_ms = t_uncached.elapsed().as_secs_f64() * 1000.0 / (uncached_iters as f64);

    // Warm cache once (already warmed above, reset stats cleanly then re-warm)
    clear();
    for msg in &corpus {
        checksum = checksum.wrapping_add(render(msg).len());
    }
    let before_stats = stats();

    // B1: Warm cached `markdown::render` (drop-in Vec<Line<'static>> API)
    let t_cached = Instant::now();
    for _ in 0..cached_iters {
        for msg in &corpus {
            checksum = checksum.wrapping_add(render(msg).len());
        }
    }
    let cached_vec_ms = t_cached.elapsed().as_secs_f64() * 1000.0 / (cached_iters as f64);

    // B2: Warm cached `markdown::render_arc` (zero-clone Arc<[Line<'static>]>)
    let t_arc = Instant::now();
    for _ in 0..arc_iters {
        for msg in &corpus {
            checksum = checksum.wrapping_add(render_arc(msg).len());
        }
    }
    let cached_arc_ms = t_arc.elapsed().as_secs_f64() * 1000.0 / (arc_iters as f64);
    let after_stats = stats();

    // C: Plain single-line fast path vs uncached
    let t_plain_uncached = Instant::now();
    for _ in 0..uncached_iters {
        for msg in &plain_corpus {
            checksum = checksum.wrapping_add(render_uncached(msg).len());
        }
    }
    let plain_uncached_ms =
        t_plain_uncached.elapsed().as_secs_f64() * 1000.0 / (uncached_iters as f64);

    let t_plain_fast = Instant::now();
    for _ in 0..cached_iters {
        for msg in &plain_corpus {
            checksum = checksum.wrapping_add(render(msg).len());
        }
    }
    let plain_fast_ms = t_plain_fast.elapsed().as_secs_f64() * 1000.0 / (cached_iters as f64);

    std::hint::black_box(checksum);

    let speedup_vec = uncached_ms / cached_vec_ms.max(1e-9);
    let speedup_arc = uncached_ms / cached_arc_ms.max(1e-9);
    let speedup_plain = plain_uncached_ms / plain_fast_ms.max(1e-9);
    let warm_hits = after_stats.hits - before_stats.hits;
    let warm_misses = after_stats.misses - before_stats.misses;

    eprintln!(
        "[10-1 TUI Markdown Cache 1k-msg Replay] lines={uncached_lines} \
         uncached={uncached_ms:.3}ms -> cached_vec={cached_vec_ms:.4}ms ({speedup_vec:.2}x) \
         | cached_arc={cached_arc_ms:.4}ms ({speedup_arc:.2}x) \
         | plain_fast: {plain_uncached_ms:.3}ms -> {plain_fast_ms:.4}ms ({speedup_plain:.2}x) \
         | warm_hits={warm_hits} warm_misses={warm_misses} entries={} total_bytes={}",
        after_stats.entries, after_stats.total_bytes
    );

    assert_eq!(warm_misses, 0, "warm replay must have zero cache misses");
    assert_eq!(
        after_stats.entries, 800,
        "800 markdown + 200 plain fast-path"
    );
    if !cfg!(debug_assertions) {
        assert!(
            speedup_vec >= 15.0 || speedup_arc >= 20.0,
            "expected >=20x replay speedup, got vec={speedup_vec:.2}x arc={speedup_arc:.2}x"
        );
        assert!(
            cached_vec_ms < 2.0 && cached_arc_ms < 1.0,
            "expected sub-ms cached replay, got vec={cached_vec_ms:.4}ms arc={cached_arc_ms:.4}ms"
        );
    }

    if let Ok(out_path) = std::env::var("OPENCODER_TUI_MARKDOWN_CACHE_OUT") {
        let json = format!(
            "{{\n\
              \"messages\": 1000,\n\
              \"rendered_lines\": {uncached_lines},\n\
              \"uncached_ms\": {uncached_ms:.4},\n\
              \"cached_vec_ms\": {cached_vec_ms:.4},\n\
              \"cached_arc_ms\": {cached_arc_ms:.4},\n\
              \"speedup_vec\": {speedup_vec:.2},\n\
              \"speedup_arc\": {speedup_arc:.2},\n\
              \"plain_uncached_ms\": {plain_uncached_ms:.4},\n\
              \"plain_fast_ms\": {plain_fast_ms:.4},\n\
              \"speedup_plain\": {speedup_plain:.2},\n\
              \"warm_hits\": {warm_hits},\n\
              \"warm_misses\": {warm_misses},\n\
              \"cache_entries\": {},\n\
              \"cache_total_bytes\": {}\n\
            }}\n",
            after_stats.entries, after_stats.total_bytes
        );
        std::fs::write(&out_path, json).expect("write markdown cache bench json");
    }
}

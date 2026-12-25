//! Equivalence & streaming performance benchmark for incremental `ViewportCache` (05-2).

use std::time::Instant;

use opencoder_session::SessionEvent;
use opencoder_tui::chat::{ChatBlock, ChatView, Step, ToolCall};
use opencoder_tui::render_viewport::ViewportCache;
use ratatui::text::Line;

fn build_2k_chat(pairs: usize) -> ChatView {
    let mut chat = ChatView::default();
    chat.blocks.reserve(pairs * 2 + 2);
    for i in 0..pairs {
        chat.blocks.push(ChatBlock::User {
            rendered: vec![Line::from(format!(
                "Prompt #{i}: inspect module layout, check edge cases, and keep formatting aligned."
            ))],
        });
        chat.blocks.push(ChatBlock::Assistant {
            raw: format!("Answer #{i}"),
            rendered: vec![
                Line::from(format!(
                    "Response #{i}: we keep each history block cached with its wrapped row table."
                )),
                Line::from(
                    "Streaming tokens at the tail only re-flatten the active block and patch \
                     the suffix of the prefix-sum tables in O(1) amortized time.",
                ),
                Line::from(
                    "Scrolling, hit-testing, and copy mode remain bit-for-bit identical to a \
                     full ViewportCache::build across every terminal width.",
                ),
            ],
            done: true,
        });
    }
    chat.turn_block_start = chat.blocks.len();
    chat
}

fn assert_cache_matches_full(
    inc: &ViewportCache,
    chat: &ChatView,
    width: u16,
    anim_tick: u32,
    now_ms: i64,
    include_live: bool,
) {
    let full = if include_live {
        ViewportCache::build(chat, width, anim_tick, now_ms)
    } else {
        ViewportCache::build_for_copy(chat, width, anim_tick, now_ms)
    };
    assert_eq!(inc.width(), full.width(), "width mismatch");
    assert_eq!(inc.includes_live(), full.includes_live(), "mode mismatch");
    assert_eq!(inc.lines(), full.lines(), "flattened lines mismatch");
    assert_eq!(inc.total_rows(), full.total_rows(), "total_rows mismatch");

    let n_lines = full.lines().len();
    for probe in [
        0,
        1,
        n_lines / 4,
        n_lines / 2,
        n_lines.saturating_sub(1),
        n_lines,
    ] {
        assert_eq!(
            inc.row_of_line(probe),
            full.row_of_line(probe),
            "row_of_line({probe}) mismatch"
        );
    }
    let total = full.total_rows();
    for row in [0, total / 3, total / 2, total.saturating_sub(1)] {
        assert_eq!(
            inc.line_at_row(row),
            full.line_at_row(row),
            "line_at_row({row}) mismatch"
        );
        assert_eq!(
            inc.visible_window(row, 30),
            full.visible_window(row, 30),
            "visible_window({row}, 30) mismatch"
        );
    }

    // Verify all 6 clickable header kinds map to identical screen rows.
    for h in chat.thinking_headers() {
        assert_eq!(
            inc.row_of_line(h.header_line_idx),
            full.row_of_line(h.header_line_idx)
        );
    }
    for h in chat.subagent_headers() {
        assert_eq!(
            inc.row_of_line(h.header_line_idx),
            full.row_of_line(h.header_line_idx)
        );
    }
    for h in chat.subagent_group_headers() {
        assert_eq!(
            inc.row_of_line(h.header_line_idx),
            full.row_of_line(h.header_line_idx)
        );
    }
    for h in chat.tool_call_headers() {
        assert_eq!(
            inc.row_of_line(h.header_line_idx),
            full.row_of_line(h.header_line_idx)
        );
    }
    for h in chat.live_headers() {
        assert_eq!(
            inc.row_of_line(h.header_line_idx),
            full.row_of_line(h.header_line_idx)
        );
    }
    for h in chat.compaction_headers() {
        assert_eq!(
            inc.row_of_line(h.header_line_idx),
            full.row_of_line(h.header_line_idx)
        );
    }
}

#[test]
fn incremental_matches_full_across_middle_toggles_merges_resize_and_view_switch() {
    let mut chat = build_2k_chat(20);
    chat.blocks.insert(
        4,
        ChatBlock::Thinking {
            text: "line1\nline2\nline3".into(),
            collapsed: true,
            sealed: true,
        },
    );
    chat.blocks.insert(
        10,
        ChatBlock::StepGroup {
            steps: vec![Step {
                thinking_raw: "plan step".into(),
                thinking: vec![Line::from("plan step")],
                thinking_dirty: false,
                calls: vec![ToolCall {
                    id: "c1".into(),
                    header: Line::from("read foo.rs"),
                    output: vec![Line::from("fn main() {}")],
                    started_at_ms: Some(100),
                    elapsed_ms: Some(12),
                    expanded: false,
                }],
                open: false,
                calls_open: false,
                sealed: true,
            }],
            open: false,
            progress_active: false,
        },
    );
    let sub_view = build_2k_chat(3);
    chat.blocks.push(ChatBlock::Subagent {
        id: "sub-1".into(),
        child_session_id: "sess-1".into(),
        kind: "research".into(),
        prompt: "scan".into(),
        view: sub_view.clone(),
        done: false,
        ok: false,
        cancelled: false,
        summary: String::new(),
        started_at_ms: 1_000,
        elapsed_ms: None,
    });
    chat.blocks.push(ChatBlock::Compaction {
        text: "summary\npart2".into(),
        collapsed: true,
        streaming: false,
    });
    chat.turn_block_start = chat.blocks.len();

    let mut cache = ViewportCache::build(&chat, 80, 0, 2_000);
    assert_cache_matches_full(&cache, &chat, 80, 0, 2_000, true);

    // 1. Toggle middle Thinking block (only 1 block should recompute + animated subagent).
    if let ChatBlock::Thinking { collapsed, .. } = &mut chat.blocks[4] {
        *collapsed = false;
    }
    cache.refresh_incremental(&chat, 80, 1, 3_000);
    assert_cache_matches_full(&cache, &chat, 80, 1, 3_000, true);

    // 2. Toggle StepGroup open + nested step + tool call output.
    if let ChatBlock::StepGroup { open, steps, .. } = &mut chat.blocks[10] {
        *open = true;
        steps[0].open = true;
        steps[0].calls_open = true;
        steps[0].calls[0].expanded = true;
    }
    cache.refresh_incremental(&chat, 80, 2, 4_000);
    assert_cache_matches_full(&cache, &chat, 80, 2, 4_000, true);

    // 3. Stream tail tokens + seal Assistant block.
    for tick in 3..8u32 {
        chat.apply(&SessionEvent::TextDelta(format!(
            " token-{tick}\nline-{tick} wrapping content across columns."
        )));
        cache.refresh_incremental(&chat, 80, tick, 4_000 + i64::from(tick) * 333);
        assert_cache_matches_full(&cache, &chat, 80, tick, 4_000 + i64::from(tick) * 333, true);
    }
    chat.apply(&SessionEvent::LlmRoundEnd);
    cache.refresh_incremental(&chat, 80, 8, 7_000);
    assert_cache_matches_full(&cache, &chat, 80, 8, 7_000, true);

    // 4. Toggle subagent collapse + compaction auto-fold.
    chat.subagents_auto_folded = true;
    cache.refresh_incremental(&chat, 80, 9, 8_000);
    assert_cache_matches_full(&cache, &chat, 80, 9, 8_000, true);
    chat.subagents_collapsed = true;
    cache.refresh_incremental(&chat, 80, 10, 9_000);
    assert_cache_matches_full(&cache, &chat, 80, 10, 9_000, true);

    // 5. Terminal resize to narrower width.
    cache.refresh_incremental(&chat, 48, 10, 9_000);
    assert_cache_matches_full(&cache, &chat, 48, 10, 9_000, true);

    // 6. Switch to a distinct ChatView (subagent perspective, different view_id).
    cache.refresh_incremental(&sub_view, 48, 10, 9_000);
    assert_cache_matches_full(&cache, &sub_view, 48, 10, 9_000, true);
}

#[test]
fn streaming_2000_blocks_500_updates_equivalence_and_benchmark() {
    const HISTORY_PAIRS: usize = 1_000; // 2,000 history blocks
    const UPDATES: usize = 500;
    const WIDTH: u16 = 80;

    let mut chat_inc = build_2k_chat(HISTORY_PAIRS);
    let mut chat_full = chat_inc.clone();
    assert_eq!(chat_inc.blocks.len(), 2_000);

    // Initial cold build
    let mut inc = ViewportCache::build(&chat_inc, WIDTH, 0, 1_000);

    // Incremental 500 tail streaming updates
    let t_inc = Instant::now();
    for i in 0..UPDATES {
        let delta = if i % 10 == 0 {
            format!("\nchunk-{i:03} streaming output line with enough characters to wrap nicely")
        } else {
            format!(" tok{i}")
        };
        chat_inc.apply(&SessionEvent::TextDelta(delta));
        inc.refresh_incremental(&chat_inc, WIDTH, (i as u32) + 1, 1_000 + (i as i64) * 333);
    }
    let after_total_ms = t_inc.elapsed().as_secs_f64() * 1000.0;
    let after_per_refresh_ms = after_total_ms / (UPDATES as f64);

    // Baseline full rebuild (measure 50 real full rebuilds in debug, all 500 in release,
    // keeping total wall time fast while applying the exact same 500 deltas!).
    let full_sample_stride = if cfg!(debug_assertions) { 10 } else { 1 };
    let mut full_samples = 0usize;
    let mut last_full = None;
    let t_full = Instant::now();
    for i in 0..UPDATES {
        let delta = if i % 10 == 0 {
            format!("\nchunk-{i:03} streaming output line with enough characters to wrap nicely")
        } else {
            format!(" tok{i}")
        };
        chat_full.apply(&SessionEvent::TextDelta(delta));
        if i % full_sample_stride == 0 || i + 1 == UPDATES {
            last_full = Some(ViewportCache::build(
                &chat_full,
                WIDTH,
                (i as u32) + 1,
                1_000 + (i as i64) * 333,
            ));
            full_samples += 1;
        }
    }
    let sampled_full_ms = t_full.elapsed().as_secs_f64() * 1000.0;
    let before_per_refresh_ms = sampled_full_ms / (full_samples as f64);
    let before_total_ms = before_per_refresh_ms * (UPDATES as f64);
    let speedup = before_per_refresh_ms / after_per_refresh_ms.max(1e-9);

    // Final bit-exact equivalence check after all 500 updates!
    let full = last_full.unwrap();
    assert_eq!(inc.lines(), full.lines());
    assert_eq!(inc.total_rows(), full.total_rows());
    assert_eq!(
        inc.visible_window(inc.total_rows().saturating_sub(24), 24),
        full.visible_window(full.total_rows().saturating_sub(24), 24)
    );
    let stats = inc.stats();
    assert_eq!(stats.full_rebuilds, 1);
    assert_eq!(stats.incremental_refreshes, UPDATES as u64);
    assert_eq!(stats.blocks_reused, (2_000 * UPDATES) as u64);
    assert_eq!(stats.blocks_recomputed, (2_000 + UPDATES) as u64);

    eprintln!(
        "[05-2 TUI 2k-block x 500 updates] before={before_per_refresh_ms:.3}ms/refresh ({before_total_ms:.1}ms) -> after={after_per_refresh_ms:.4}ms/refresh ({after_total_ms:.2}ms), speedup={speedup:.1}x, stats={stats:?}"
    );

    if let Ok(out_path) = std::env::var("OPENCODER_TUI_VIEWPORT_OUT") {
        let reuse_ratio =
            (stats.blocks_reused as f64) / ((stats.blocks_reused + UPDATES as u64) as f64);
        let json = format!(
            "{{\n  \"history_blocks\": 2000,\n  \"streaming_updates\": {UPDATES},\n  \"width\": {WIDTH},\n  \"full_samples\": {full_samples},\n  \"before_per_refresh_ms\": {before_per_refresh_ms:.4},\n  \"after_per_refresh_ms\": {after_per_refresh_ms:.4},\n  \"before_total_ms\": {before_total_ms:.2},\n  \"after_total_ms\": {after_total_ms:.2},\n  \"speedup\": {speedup:.2},\n  \"full_rebuilds\": {},\n  \"incremental_refreshes\": {},\n  \"blocks_reused\": {},\n  \"blocks_recomputed\": {},\n  \"streaming_block_reuse_ratio\": {reuse_ratio:.6}\n}}\n",
            stats.full_rebuilds,
            stats.incremental_refreshes,
            stats.blocks_reused,
            stats.blocks_recomputed,
        );
        std::fs::write(&out_path, json).expect("write viewport bench json");
    }
}

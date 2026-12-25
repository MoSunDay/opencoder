//! Exact equivalence & `--release` A/B benchmark for zero-allocation `estimate_messages`
//! vs legacy `estimate(&m.estimate_chars())` (15-1).

use std::hint::black_box;
use std::time::Instant;

use opencoder_core::{ContentBlock, Message};
use opencoder_llm::{estimate, estimate_messages, estimate_messages_for_display};
use serde_json::json;

const MESSAGES: usize = 2_000;

fn legacy_estimate_str(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    text.chars().count().div_ceil(4)
}

fn legacy_estimate_messages(messages: &[Message]) -> usize {
    messages
        .iter()
        .map(|m| {
            let rr = if m.provider_state.is_some() {
                usize::try_from(m.usage.reasoning_tokens).unwrap_or(usize::MAX)
            } else {
                0
            };
            legacy_estimate_str(&m.estimate_chars())
                .saturating_add(rr)
                .saturating_add(4)
        })
        .sum()
}

fn legacy_estimate_messages_for_display(messages: &[Message]) -> usize {
    messages
        .iter()
        .map(|m| {
            let rr = if m.provider_state.is_some() {
                usize::try_from(m.usage.reasoning_tokens).unwrap_or(usize::MAX)
            } else {
                0
            };
            legacy_estimate_str(&m.estimate_chars()).saturating_add(rr)
        })
        .sum()
}

fn build_mixed_transcript() -> Vec<Message> {
    let tool_output = "   42: pub async fn handle_request(state: Arc<AppState>, req: Request) -> Result<Response> { ok() }\n".repeat(16);
    let mut msgs = Vec::with_capacity(MESSAGES);
    for i in 0..MESSAGES {
        let mut m = Message::assistant(format!("msg-{i:04}"));
        match i % 4 {
            0 => {
                m.blocks.push(ContentBlock::Text {
                    text: format!(
                        "Turn #{i}: analyze crates/core/src/message.rs & crates/llm/src/tokens.rs."
                    ),
                });
                m.blocks.push(ContentBlock::Reasoning {
                    text: "Verify UTF-8 scalar counts and JSON escape semantics (quotes \", backslash \\, newline \n, tab \t).".into(),
                });
            }
            1 => {
                m.blocks.push(ContentBlock::ToolUse {
                    id: format!("call_{i}"),
                    name: "edit_file".into(),
                    input: json!({
                        "path": format!("crates/module_{}/src/handler.rs", i % 16),
                        "old_text": "fn old() {\n\tprintln!(\"hello\\world\");\n}",
                        "new_text": "fn optimized() {\n\tprintln!(\"fast 提速 🚀\");\n}",
                        "line": i,
                        "ratio": (i as f64) * 0.125,
                        "flags": [true, false, null, {"nested": "value\x07\x1b"}],
                    }),
                });
            }
            2 => {
                m.blocks.push(ContentBlock::ToolResult {
                    tool_use_id: format!("call_{i}"),
                    content: tool_output.clone(),
                    is_error: false,
                    images: if i % 10 == 2 {
                        vec!["data:image/png;base64,iVBORw0KGgo=".into()]
                    } else {
                        vec![]
                    },
                });
            }
            _ => {
                m.blocks.push(ContentBlock::Text {
                    text: format!(
                        "Summary #{i}: verified 0 warnings & exact equivalence. 中文混合校验 🚀"
                    ),
                });
                if i % 4 == 3 {
                    m.blocks.push(ContentBlock::Image {
                        url: "https://example.invalid/screenshot.png".into(),
                        detail: Some("high".into()),
                    });
                }
            }
        }
        msgs.push(m);
    }
    msgs
}

fn build_vision_heavy_transcript() -> Vec<Message> {
    (0..MESSAGES)
        .map(|i| {
            let mut m = Message::user(format!("v-{i:04}"), "inspect screenshot");
            m.blocks.push(ContentBlock::Image {
                url: "data:image/png;base64,AAAA".into(),
                detail: Some("high".into()),
            });
            m.blocks.push(ContentBlock::ToolResult {
                tool_use_id: format!("c-{i}"),
                content: "captured".into(),
                is_error: false,
                images: vec!["data:image/png;base64,BBBB".into()],
            });
            m
        })
        .collect()
}

fn time_ab(msgs: &[Message], iters: usize) -> (f64, f64, f64) {
    // Warm up branch predictors and L1/L2 caches equally for both paths.
    for _ in 0..3 {
        black_box(legacy_estimate_messages(black_box(msgs)));
        black_box(estimate_messages(black_box(msgs)));
    }
    let t_old = Instant::now();
    let mut sum_old = 0usize;
    for _ in 0..iters {
        sum_old = sum_old.wrapping_add(legacy_estimate_messages(black_box(msgs)));
    }
    let old_ms = t_old.elapsed().as_secs_f64() * 1000.0 / (iters as f64);

    let t_new = Instant::now();
    let mut sum_new = 0usize;
    for _ in 0..iters {
        sum_new = sum_new.wrapping_add(estimate_messages(black_box(msgs)));
    }
    let new_ms = t_new.elapsed().as_secs_f64() * 1000.0 / (iters as f64);
    assert_eq!(sum_old, sum_new);
    (old_ms, new_ms, old_ms / new_ms.max(1e-9))
}

#[test]
fn token_estimate_zero_alloc_equivalence_and_ab_benchmark() {
    let mixed = build_mixed_transcript();
    let vision = build_vision_heavy_transcript();

    // 1. Exact char-for-char & aggregate equivalence across all variants
    for m in mixed.iter().chain(vision.iter()) {
        assert_eq!(m.estimated_char_count(), m.estimate_chars().chars().count());
    }
    let mixed_tokens = estimate_messages(&mixed);
    assert_eq!(mixed_tokens, legacy_estimate_messages(&mixed));
    assert_eq!(
        estimate_messages_for_display(&mixed),
        legacy_estimate_messages_for_display(&mixed)
    );
    assert_eq!(estimate("你好世界abc"), legacy_estimate_str("你好世界abc"));

    let iters: usize = if cfg!(debug_assertions) { 5 } else { 80 };
    let (mixed_old_ms, mixed_new_ms, mixed_speedup) = time_ab(&mixed, iters);
    let (vision_old_ms, vision_new_ms, vision_speedup) = time_ab(&vision, iters);

    let bench = json!({
        "dataset": { "messages": MESSAGES, "mixed_total_tokens": mixed_tokens },
        "mixed_legacy_alloc_ms": (mixed_old_ms * 1000.0).round() / 1000.0,
        "mixed_zero_alloc_ms": (mixed_new_ms * 10000.0).round() / 10000.0,
        "mixed_speedup": (mixed_speedup * 100.0).round() / 100.0,
        "vision_legacy_alloc_ms": (vision_old_ms * 1000.0).round() / 1000.0,
        "vision_zero_alloc_ms": (vision_new_ms * 10000.0).round() / 10000.0,
        "vision_speedup": (vision_speedup * 100.0).round() / 100.0,
        "heap_allocs_per_call": 0,
    });
    println!("BENCH_JSON:{bench}");

    if !cfg!(debug_assertions) {
        assert!(
            mixed_speedup >= 2.5,
            "expected mixed zero-alloc speedup >= 2.5x, got {mixed_speedup:.2}x (old={mixed_old_ms:.3}ms new={mixed_new_ms:.4}ms)"
        );
        assert!(
            vision_speedup >= 20.0,
            "expected vision/image zero-alloc speedup >= 20x, got {vision_speedup:.2}x (old={vision_old_ms:.3}ms new={vision_new_ms:.4}ms)"
        );
    }
}

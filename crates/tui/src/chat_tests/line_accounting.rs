use super::super::*;
use ratatui::text::{Line, Span};

/// Build an empty-image block (the A2 case): `rendered` empty → flatten_with
/// emits a `"(unable to render)"` placeholder.
fn image_empty(name: &str) -> ChatBlock {
    ChatBlock::Image {
        filename: name.into(),
        rendered: Vec::new(),
    }
}

/// Build a non-empty image block with N rendered lines.
fn image_n(name: &str, n: usize) -> ChatBlock {
    ChatBlock::Image {
        filename: name.into(),
        rendered: (0..n).map(|_| Line::from(Span::raw("#"))).collect(),
    }
}

/// Build a streaming (`done: false`) assistant block.
fn assistant_streaming(raw: &str) -> ChatBlock {
    ChatBlock::Assistant {
        raw: raw.into(),
        rendered: Vec::new(),
        done: false,
    }
}

/// Build a finalized (`done: true`) assistant block with the given rendered lines.
fn assistant_done(n: usize) -> ChatBlock {
    ChatBlock::Assistant {
        raw: String::new(),
        rendered: (0..n).map(|_| Line::from(Span::raw("ok"))).collect(),
        done: true,
    }
}

/// Build a marker block with `n` lines.
fn marker_n(n: usize) -> ChatBlock {
    ChatBlock::Marker((0..n).map(|_| Line::from(Span::raw(""))).collect())
}

/// Build one tool call with `out_lines` output lines.
fn tool_call(id: &str, out_lines: usize) -> ToolCall {
    ToolCall {
        id: id.into(),
        header: Line::from(Span::raw(format!("\u{25b8} {id}"))),
        output: (0..out_lines)
            .map(|_| Line::from(Span::raw("out")))
            .collect(),
        started_at_ms: Some(0),
        elapsed_ms: Some(0),
        expanded: false,
    }
}

/// Build a single-call step group in its default (collapsed) state: the
/// group row + trailing blank = 2 lines.
fn step_group_closed() -> ChatBlock {
    ChatBlock::StepGroup {
        steps: vec![Step {
            thinking_raw: String::new(),
            thinking: Vec::new(),
            thinking_dirty: false,
            calls: vec![tool_call("t", 1)],
            open: false,
            calls_open: false,
            sealed: false,
        }],
        open: false,
        progress_active: false,
    }
}

/// Verify the global invariant: the per-block line accounting in
/// `collect_headers` (which feeds mouse hit-rects via `*_headers()`) must sum
/// to exactly the number of lines `flatten_with` emits. If any single block
/// mis-counts, the total drifts and `expected != actual`.
pub(super) fn assert_line_accounting_matches(view: &ChatView) {
    let actual = view.flatten_with(0, 0).len();

    // Reconstruct the expected total by running the SAME per-block accounting
    // that collect_headers uses. We do it independently here so a divergence
    // between collect_headers and flatten_with is caught regardless of which
    // side regresses. (collect_headers is private, so we mirror its math.)
    let mut expected = 0usize;
    // Subagent GROUP header (see flatten_with): one line before each maximal
    // contiguous run of `Subagent` blocks, in both disclosure states. The
    // walk follows `steps::render_order` (a run between a ladder and its
    // Say renders above the pair) and counts the blank that separates a
    // subagent section from the Say below it.
    let mut prev_was_sub = false;
    // Compaction auto-fold state for the CURRENT run (the flatten walk and
    // `collect_headers` mirror this read-at-run-start, hold-for-the-run).
    let mut run_auto_fold = false;
    let mut prev_was_bg = false;
    let mut bg_run_auto_fold = false;
    for bi in super::super::steps::render_order(&view.blocks) {
        let block = &view.blocks[bi];
        let is_sub = matches!(block, ChatBlock::Subagent { .. });
        if is_sub && !prev_was_sub {
            run_auto_fold = view.subagent_run_auto_collapsed(bi);
            expected += 1; // `> subagents` / `▸ subagents` group header
        }
        let is_bg = matches!(block, ChatBlock::BgShell { .. });
        if is_bg && !prev_was_bg {
            bg_run_auto_fold = view.subagent_run_auto_collapsed(bi);
            if bg_run_auto_fold {
                expected += 1; // `▸ bg shells` collapsed header
            }
        }
        if (prev_was_sub && !is_sub || prev_was_bg && !is_bg)
            && super::super::steps::opens_with_say(&view.blocks, bi)
        {
            expected += 1; // blank between the section and the Say
        }
        prev_was_sub = is_sub;
        prev_was_bg = is_bg;
        // Pair merge (see flatten_with): a StepGroup whose Say — the NEXT
        // block, or behind `Subagent` blocks (`steps::say_after_group`,
        // transparent to the pair) — is SEALED (`done: true`) renders one
        // merged header row and the Say renders body only — both sides of
        // the pair lose one line. An OPEN Say RETIRES the whole ladder — the
        // group contributes no rows (only its live-region rows, if armed).
        let group_say =
            super::super::steps::say_after_group(&view.blocks, bi).and_then(|i| view.blocks.get(i));
        let say_merged_after_group =
            matches!(group_say, Some(ChatBlock::Assistant { done: true, .. }));
        let say_streams_after_group =
            matches!(group_say, Some(ChatBlock::Assistant { done: false, .. }));
        let say_merged_into_group =
            super::super::steps::group_before_say(&view.blocks, bi).is_some();
        match block {
            ChatBlock::Marker(lines) => expected += lines.len(),
            ChatBlock::User { rendered } => expected += 1 + rendered.len(),
            ChatBlock::Assistant {
                raw,
                rendered,
                done,
            } => {
                // While the Say STREAMS it renders standalone: the `say:`
                // header plus every RAW body row (no merge, no preview
                // dedup). Once sealed, the merged pair skips the header
                // row and dedups the body against the preview (mirrors
                // `flatten_with`'s Assistant arm).
                if !*done {
                    expected += 1 + crate::chat::assistant_rows(raw).len();
                } else {
                    if !say_merged_into_group {
                        expected += 1;
                    }
                    expected += if say_merged_into_group {
                        super::super::step_render::merged_say_body_decision(rendered)
                            .visible_len(rendered.len())
                    } else {
                        rendered.len()
                    };
                }
            }
            ChatBlock::Thinking {
                text, collapsed, ..
            } => {
                expected += 1;
                if !collapsed {
                    expected += text.lines().count();
                }
            }
            ChatBlock::Compaction {
                text, collapsed, ..
            } => {
                expected += 1;
                if !collapsed {
                    expected += text.lines().count();
                }
            }
            ChatBlock::StepGroup {
                steps,
                open,
                progress_active,
                ..
            } => {
                // Mirrors the StepGroup arm in collect_headers: the LADDER
                // renders SETTLED steps only (`steps::settled_steps`) —
                // group row (or merged Say header when the next block is
                // the Say) plus its separator blank, then the three-level
                // ladder while open, then one trailing blank (skipped for
                // a CLOSED merged pair and when a final expanded call's
                // separator blank already terminates the block). While the
                // group runs, the in-flight LAST step streams ONLY in the
                // TURN LIVE REGION whose rows ride right below the ladder
                // — while the FIRST step is still in flight the block
                // itself renders ONLY the region's rows.
                let ladder = super::super::steps::settled_steps(*progress_active, steps);
                let live_rows = if *progress_active && !steps.is_empty() {
                    // `anim_tick` never changes the region's line count.
                    super::super::live_turn::render_lines(steps, 0, view.live_collapsed).len()
                } else {
                    0
                };
                if !((*progress_active && ladder.is_empty()) || say_streams_after_group) {
                    expected += 1; // group row (or merged Say header row)
                    if say_merged_after_group {
                        // 合并头部行之后的空行（与 flatten_step_group 同步）。
                        expected += 1;
                    }
                    if *open {
                        for s in ladder {
                            expected += 1; // step row
                            if s.open {
                                if !s.thinking.is_empty() {
                                    expected += 1 + s.thinking.len();
                                }
                                if !s.calls.is_empty() {
                                    expected += 1; // calls aggregation row
                                    if s.calls_open {
                                        for c in &s.calls {
                                            expected +=
                                                1 + if c.expanded { 1 + c.output.len() } else { 0 };
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Exactly one blank after the group: a final expanded
                    // call's separator blank (counted per call above)
                    // doubles as the trailing blank.
                    let ends_on_expanded_call = *open
                        && ladder.last().is_some_and(|s| {
                            s.open && s.calls_open && s.calls.last().is_some_and(|c| c.expanded)
                        });
                    if !ends_on_expanded_call && (*open || !say_merged_after_group) {
                        expected += 1; // trailing blank
                    }
                }
                expected += live_rows; // the live region rides below the ladder
            }
            ChatBlock::Image { rendered, .. } => {
                expected +=
                    1 + if rendered.is_empty() {
                        1
                    } else {
                        rendered.len()
                    } + 1;
            }
            ChatBlock::Subagent { .. } => {
                // The row renders only while EXPANDED (the view-wide user
                // fold, or the compaction auto-fold for the runs above the
                // newest `Compaction` block) — collapsed, the group header
                // (counted above) is the run's only line.
                if !(view.subagents_collapsed || run_auto_fold) {
                    expected += 1;
                }
            }
            ChatBlock::BgShell { .. } => {
                if !bg_run_auto_fold {
                    expected += 1;
                }
            }
            ChatBlock::Plan { rendered, .. } => {
                expected += 1 + rendered.len() + 1;
            }
        }
    }
    assert_eq!(
        actual, expected,
        "flatten_with emitted {actual} lines but collect_headers accounts {expected}"
    );
}

fn view_with(blocks: Vec<ChatBlock>) -> ChatView {
    ChatView {
        blocks,
        ..Default::default()
    }
}

#[test]
fn image_empty_drifts_alignment_a2() {
    // Bug A2: an empty-rendered Image emits a "(unable to render)" placeholder
    // (3 lines total). A non-empty-following block must still align.
    let v = view_with(vec![image_empty("a.png"), marker_n(2)]);
    assert_line_accounting_matches(&v);

    // The marker should start at line index 3 (header + placeholder + blank).
    let flat = v.flatten();
    assert_eq!(flat.len(), 5);
    // header[0] = "[image: a.png]", [1] = placeholder, [2] = blank, [3..] marker
    let join: Vec<String> = flat
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.clone()).collect())
        .collect();
    assert!(join[0].contains("a.png"));
    assert!(join[1].contains("unable to render"));
}

#[test]
fn image_nonempty_alignment() {
    let v = view_with(vec![image_n("b.png", 2), marker_n(1)]);
    assert_line_accounting_matches(&v);
    assert_eq!(v.flatten().len(), 1 + 2 + 1 + 1);
}

#[test]
fn assistant_streaming_trailing_newline_a3() {
    // Bug A3 regression root: `raw` ends with `\n` and must not invent an
    // extra empty split element. An OPEN Say is transcript content now:
    // the `say:` header plus the RAW rows (trailing empty element dropped).
    let v = view_with(vec![assistant_streaming("only\n"), marker_n(1)]);
    assert_line_accounting_matches(&v);
    // 1 (say: header) + 1 (raw row "only") + 1 (marker) = 3
    assert_eq!(v.flatten().len(), 3);
}

#[test]
fn assistant_streaming_no_trailing_newline() {
    let v = view_with(vec![assistant_streaming("a\nb"), marker_n(1)]);
    assert_line_accounting_matches(&v);
    // 1 (say: header) + 2 (raw rows "a" and "b") + 1 (marker) = 4
    assert_eq!(v.flatten().len(), 4);
}

#[test]
fn assistant_done_alignment() {
    let v = view_with(vec![assistant_done(3), marker_n(1)]);
    assert_line_accounting_matches(&v);
    // 1 header + 3 rendered + 1 marker = 5
    assert_eq!(v.flatten().len(), 5);
}

#[test]
fn marker_only_alignment() {
    let v = view_with(vec![marker_n(4)]);
    assert_line_accounting_matches(&v);
    assert_eq!(v.flatten().len(), 4);
}

#[test]
fn mixed_sequence_alignment() {
    // All six required cases composed, with a trailing step group so we can
    // also verify header line indices point at the right rendered line.
    let v = view_with(vec![
        image_empty("x.png"),        // 3 lines
        image_n("y.png", 2),         // 4 lines
        assistant_streaming("p\n"),  // 2 lines (say: header + raw "p")
        assistant_streaming("q\nr"), // 3 lines (say: header + raw "q"/"r")
        assistant_done(2),           // 3 lines
        marker_n(1),                 // 1 line
        step_group_closed(),         // 2 lines (group row + blank)
    ]);
    assert_line_accounting_matches(&v);

    // Verify the group-row header_line_idx points at the actual group row.
    let flat = v.flatten();
    let headers = v.tool_call_headers();
    assert_eq!(headers.len(), 1, "expected exactly the group row");
    let idx = headers[0].header_line_idx;
    assert!(
        idx < flat.len(),
        "header_line_idx {idx} out of range (flat len {})",
        flat.len()
    );
    let line_text: String = flat[idx].spans.iter().map(|s| s.content.clone()).collect();
    assert!(
        line_text.contains("1 Step"),
        "header_line_idx {idx} points at {:?}, expected the group row",
        line_text
    );
    // Expected group-row position = 3 + 4 + 2 + 3 + 3 + 1 (marker) = 16.
    assert_eq!(idx, 16, "group row should land at line 16");
}

#[test]
fn empty_image_followed_by_tool_alignment() {
    // The original A2 failure mode: empty Image then a Tool block. Before the
    // fix collect_headers counted 2 for the Image but flatten_with emitted 3,
    // so the tool hit-rect landed one line too early.
    let v = view_with(vec![image_empty("z.png"), step_group_closed()]);
    assert_line_accounting_matches(&v);

    let flat = v.flatten();
    let headers = v.tool_call_headers();
    assert_eq!(headers.len(), 1);
    let idx = headers[0].header_line_idx;
    // 0=image header, 1=placeholder, 2=blank, 3=group row (collapsed group).
    assert_eq!(idx, 3);
    let line_text: String = flat[idx].spans.iter().map(|s| s.content.clone()).collect();
    assert!(line_text.contains("1 Step"), "got {:?}", line_text);
}

#[path = "line_accounting/step_ladder.rs"]
mod step_ladder;
#[path = "line_accounting/subagent_group.rs"]
mod subagent_group;

//! Transcript flatten — the rendering half of `ChatView`, split from
//! `chat.rs` for the line gate (second `impl ChatView`, same pattern as
//! `chat_plan.rs`). `flatten_with` is the SINGLE source of rendered line
//! shapes: `collect_headers` mirrors its per-block accounting so mouse
//! hit-rects stay aligned with the live render.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::live_turn;
use super::{
    assistant_rows, push_duration_span, render_collapsible, step_render, SayHeader,
    GROUP_ROW_CLOSED_PREFIX, LIVE_ROW_OPEN_PREFIX, PLAN_HEADER, ROLE_SAY_HEADER, ROLE_USER_HEADER,
    SPINNER, SUBAGENT_GROUP_LABEL,
};
use super::{steps, theme, types, ChatBlock, ChatView};

/// The SUBAGENT GROUP header row — ONE per maximal contiguous run of
/// `ChatBlock::Subagent` blocks (`flatten_opts`): `{prefix}{SUBAGENT_GROUP_LABEL}`,
/// i.e. `> subagents` while the run's rows follow and `▸ subagents` while
/// the view is collapsed to the header. Styled exactly like the TURN LIVE
/// REGION header (`live_turn::render_lines`): dim warn color. Unlike that
/// transient region it is transcript STRUCTURE, so copy mode keeps it.
fn subagent_group_header_line(collapsed: bool) -> Line<'static> {
    let prefix = if collapsed {
        GROUP_ROW_CLOSED_PREFIX
    } else {
        LIVE_ROW_OPEN_PREFIX
    };
    Line::from(Span::styled(
        format!("{prefix}{SUBAGENT_GROUP_LABEL}"),
        Style::default()
            .fg(theme::warn_color())
            .add_modifier(Modifier::DIM),
    ))
}

impl ChatView {
    /// Flatten all blocks into a single `Vec<Line>` for rendering, using
    /// `anim_tick` advances running subagent and step-progress spinners. Delegated to
    /// by `flatten()` (which passes `0`) for non-render callers (selection,
    /// scroll-counting, tests) — line counts are identical across tick values,
    /// so hit-rects and selection math stay aligned with the live render.
    pub fn flatten_with(&self, anim_tick: u32, now_ms: i64) -> Vec<Line<'static>> {
        self.flatten_opts(anim_tick, now_ms, true)
    }

    /// Copy-mode flatten: same shapes as [`Self::flatten_with`] minus the
    /// TURN LIVE REGION — its rows are transient streaming UI, never
    /// transcript content, so copy text (and copy-mode scroll geometry)
    /// excludes the whole region while the turn still streams. The
    /// `> subagents` group header is transcript STRUCTURE and stays.
    pub fn flatten_for_copy(&self, anim_tick: u32, now_ms: i64) -> Vec<Line<'static>> {
        self.flatten_opts(anim_tick, now_ms, false)
    }

    fn flatten_opts(&self, anim_tick: u32, now_ms: i64, include_live: bool) -> Vec<Line<'static>> {
        let mut out = Vec::with_capacity(self.blocks.len() * 2);
        // SUBAGENT GROUP header: every maximal contiguous run of
        // `ChatBlock::Subagent` blocks opens with ONE `> subagents` /
        // `▸ subagents` row (view-wide `subagents_collapsed`) — the run
        // state is updated BEFORE the match so arms that `continue` (the
        // streaming Say) cannot desync it. `collect_headers`
        // (`chat_headers.rs`) mirrors this line for line.
        let mut in_subagent_run = false;
        // Compaction auto-fold state for the CURRENT run: armed by
        // `subagents_auto_folded`, scoped to the runs above the newest
        // `Compaction` block — read at the run's first block, then held for
        // the whole run (mirrored line for line by `collect_headers`).
        let mut run_auto_fold = false;
        let mut in_bg_run = false;
        let mut bg_run_auto_fold = false;
        for bi in steps::render_order(&self.blocks) {
            let block = &self.blocks[bi];
            let is_subagent = matches!(block, ChatBlock::Subagent { .. });
            if is_subagent && !in_subagent_run {
                run_auto_fold = self.subagent_run_auto_collapsed(bi);
                out.push(subagent_group_header_line(
                    self.subagents_collapsed || run_auto_fold,
                ));
            }
            let is_bg = matches!(block, ChatBlock::BgShell { .. });
            if is_bg && !in_bg_run {
                bg_run_auto_fold = self.subagent_run_auto_collapsed(bi);
                if bg_run_auto_fold {
                    out.push(super::bg::bg_shell_collapsed_header_line());
                }
            }
            // BLANK between a subagent/bg-shell section and the Say below it:
            // the Say never shares the section's visual group —
            // `steps::render_order` hoists the section above the Say pair
            // (it must not cut through the Say), and this row keeps the two
            // apart. Mirrored line for line by `collect_headers`.
            if (in_subagent_run && !is_subagent || in_bg_run && !is_bg)
                && steps::opens_with_say(&self.blocks, bi)
            {
                out.push(Line::from(""));
            }
            in_subagent_run = is_subagent;
            in_bg_run = is_bg;
            match block {
                ChatBlock::Marker(lines) => out.extend(lines.iter().cloned()),
                ChatBlock::User { rendered } => {
                    out.push(Line::from(Span::styled(
                        ROLE_USER_HEADER,
                        Style::default()
                            .fg(theme::user_color())
                            .add_modifier(Modifier::BOLD),
                    )));
                    out.extend(types::indented(rendered, 4));
                }
                ChatBlock::Assistant {
                    raw,
                    rendered,
                    done,
                } => {
                    // The Say is TRANSCRIPT CONTENT both while streaming
                    // and once sealed. While it STREAMS (`done == false`)
                    // the ladder above has RETIRED — the StepGroup arm
                    // emits nothing once its Say begins (the same
                    // retirement the live region gets then) — so the Say
                    // renders STANDALONE here: the `say:` header row + the
                    // running spinner hint, then its RAW body rows
                    // indented 4 — full, no preview dedup. Sealing swaps
                    // the raw rows for the rendered ones and merges the
                    // pair under a preceding StepGroup (`done == true`
                    // path below): the step count returns folded into the
                    // merged header.
                    if !*done {
                        out.push(Line::from(vec![
                            Span::styled(
                                ROLE_SAY_HEADER,
                                Style::default()
                                    .fg(theme::ok_color())
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                format!(" {} ", SPINNER[(anim_tick as usize) % SPINNER.len()]),
                                Style::default().fg(theme::warn_color()),
                            ),
                        ]));
                        let raw_rows: Vec<Line<'static>> = assistant_rows(raw)
                            .into_iter()
                            .map(|l| Line::from(l.to_string()))
                            .collect();
                        out.extend(types::indented(&raw_rows, 4));
                        continue;
                    }
                    // Visual `say:` header — mirrors the `user:` marker on
                    // prompts. When this Say's LADDER sits above it — the
                    // previous block, or behind the turn's `Subagent`
                    // blocks (`steps::group_before_say`, transparent to the
                    // pair) — the group row already renders the merged
                    // `❯ Say(n steps): <preview>` header, so the standalone
                    // header row is dropped here — the Say body follows the
                    // merged header (plus its separator blank) below. The
                    // subagent rows between ladder and Say render ABOVE the
                    // pair (`steps::render_order`), never inside it.
                    let merged = steps::group_before_say(&self.blocks, bi).is_some();
                    if !merged {
                        out.push(Line::from(Span::styled(
                            ROLE_SAY_HEADER,
                            Style::default()
                                .fg(theme::ok_color())
                                .add_modifier(Modifier::BOLD),
                        )));
                    }
                    // 合并对正文去重：头部行的 preview 已展示正文首个非空
                    // 行，正文不再重复输出该行；单行 Say 则整块不渲染。
                    let decision = if merged {
                        step_render::merged_say_body_decision(rendered)
                    } else {
                        step_render::SayBody::Full
                    };
                    let rows: &[Line<'static>] = rendered.as_slice();
                    let visible: &[Line<'static>] = match decision {
                        step_render::SayBody::Hidden => &[],
                        step_render::SayBody::Skip(n) => &rows[n.min(rows.len())..],
                        step_render::SayBody::Full => rows,
                    };
                    out.extend(types::indented(visible, 4));
                }
                ChatBlock::Thinking {
                    text, collapsed, ..
                } => {
                    out.extend(render_collapsible(
                        "\u{1f4ad}",
                        "Thinking",
                        text,
                        *collapsed,
                        Style::default()
                            .fg(theme::pink())
                            .add_modifier(Modifier::BOLD),
                        Style::default().fg(theme::muted()),
                    ));
                }
                ChatBlock::Compaction {
                    text, collapsed, ..
                } => {
                    out.extend(render_collapsible(
                        "\u{1f4dd}",
                        "Compaction",
                        text,
                        *collapsed,
                        Style::default().fg(theme::compaction_color()),
                        Style::default().fg(theme::compaction_color()),
                    ));
                }
                ChatBlock::StepGroup {
                    steps,
                    open,
                    progress_active,
                    ..
                } => {
                    // Pair lifecycle: when the Say below this group — the
                    // next block, or behind the turn's `Subagent` blocks
                    // (`steps::say_after_group`, transparent to the pair) —
                    // is SEALED (`done == true`), the two render as one
                    // clickable header row — pass the Say so
                    // `flatten_step_group` can fold the `N Steps` row into
                    // it. While the follower STREAMS (`done == false`) the
                    // ladder RETIRES entirely — it stops rendering the
                    // moment its Say begins, mirroring how the live region
                    // clears then (no lingering counting row above the
                    // streaming answer); the count returns on seal folded
                    // into the merged `Say(n steps)` header. The ladder's
                    // disclosure flags survive untouched — it re-renders
                    // from them once the pair merges.
                    let follower =
                        steps::say_after_group(&self.blocks, bi).and_then(|i| self.blocks.get(i));
                    let follower_streams =
                        matches!(follower, Some(ChatBlock::Assistant { done: false, .. }));
                    let say = match follower {
                        Some(ChatBlock::Assistant {
                            rendered,
                            done: true,
                            ..
                        }) => Some(SayHeader {
                            preview: step_render::say_preview_for(rendered),
                        }),
                        _ => None,
                    };
                    if !follower_streams {
                        step_render::flatten_step_group(
                            &mut out,
                            *open,
                            *progress_active,
                            steps,
                            anim_tick,
                            say,
                        );
                    }
                    // TURN LIVE REGION: while this group runs (armed, no
                    // Say yet) the in-flight step streams RIGHT BELOW the
                    // ladder — above any Subagent blocks that follow — as
                    // rows inside this same transcript window. Clickable
                    // via its header row (`chat_headers.rs` registers the
                    // `LiveHeader` target); `collect_headers` mirrors the
                    // row count so hit-rects below stay aligned. Copy mode
                    // omits the region (`flatten_for_copy`): transient
                    // streaming rows are never transcript content.
                    if include_live && *progress_active && !steps.is_empty() {
                        out.extend(live_turn::render_lines(
                            steps,
                            anim_tick,
                            self.live_collapsed,
                        ));
                    }
                }
                ChatBlock::Image { filename, rendered } => {
                    out.push(Line::from(Span::styled(
                        format!("[image: {filename}]"),
                        Style::default().fg(theme::muted()),
                    )));
                    if rendered.is_empty() {
                        out.push(Line::from(Span::styled(
                            "  (unable to render)",
                            Style::default().fg(theme::muted()),
                        )));
                    } else {
                        out.extend(types::indented(rendered, 4));
                    }
                    out.push(Line::from(""));
                }
                ChatBlock::Plan { rendered, .. } => {
                    out.push(Line::from(Span::styled(
                        PLAN_HEADER,
                        Style::default()
                            .fg(theme::warn_color())
                            .add_modifier(Modifier::BOLD),
                    )));
                    out.extend(types::indented(rendered, 2));
                    out.push(Line::from(""));
                }
                ChatBlock::Subagent {
                    kind,
                    prompt,
                    view,
                    done,
                    ok,
                    cancelled,
                    summary,
                    started_at_ms,
                    elapsed_ms,
                    ..
                } => {
                    // View-wide disclosure (`subagents_collapsed`) or the
                    // compaction auto-fold lives on the run's group header
                    // above: collapsed, that `▸ subagents` row is the run's
                    // ONLY line — nothing renders per block; expanded, the
                    // row is the full-detail shape below (the header carries
                    // the marker, the row carries none).
                    if self.subagents_collapsed || run_auto_fold {
                        continue;
                    }
                    let step_count = view
                        .blocks
                        .iter()
                        .filter_map(|b| match b {
                            ChatBlock::StepGroup { steps, .. } => Some(steps.len()),
                            _ => None,
                        })
                        .sum::<usize>();
                    // Status badge: animated spinner/check/cross/cancelled +
                    // word. The running spinner uses the live anim_tick.
                    let (mark, mark_color, status_word) = if *cancelled {
                        ("\u{2298}", theme::muted(), "cancelled")
                    } else if *done {
                        if *ok {
                            ("\u{2714}", theme::ok_color(), "done")
                        } else {
                            ("\u{2718}", theme::err_color(), "failed")
                        }
                    } else {
                        (
                            SPINNER[(anim_tick as usize) % SPINNER.len()],
                            theme::warn_color(),
                            "running",
                        )
                    };
                    let mut spans = vec![
                        Span::styled(
                            "\u{2937} subagent ",
                            Style::default()
                                .fg(theme::info_color())
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!("[{kind}] "), Style::default().fg(theme::accent())),
                        Span::styled(prompt.clone(), Style::default().fg(theme::muted())),
                        Span::raw(" "),
                        Span::styled(
                            format!("{mark} {status_word}, {step_count} Steps"),
                            Style::default().fg(mark_color),
                        ),
                    ];
                    push_duration_span(&mut spans, *started_at_ms, *elapsed_ms, now_ms);
                    spans.push(Span::styled(
                        " [\u{2192} view]",
                        Style::default().fg(theme::muted()),
                    ));
                    if *done && !summary.is_empty() {
                        spans.push(Span::styled(
                            format!("  {summary}"),
                            Style::default().fg(if *cancelled || *ok {
                                theme::muted()
                            } else {
                                theme::err_color()
                            }),
                        ));
                    }
                    out.push(Line::from(spans));
                }
                ChatBlock::BgShell {
                    id,
                    command,
                    done,
                    ok,
                    cancelled,
                    exit_code,
                    summary,
                    started_at_ms,
                    elapsed_ms,
                } => {
                    if !bg_run_auto_fold {
                        out.push(super::bg::format_bg_shell_line(
                            id,
                            command,
                            *done,
                            *ok,
                            *cancelled,
                            *exit_code,
                            summary,
                            *started_at_ms,
                            *elapsed_ms,
                            anim_tick,
                            now_ms,
                        ));
                    }
                }
            }
        }
        // The running turn's current step streams in the TURN LIVE REGION
        // emitted right below the running group's ladder, INSIDE these
        // lines (`chat_live_turn.rs`) — one scroll window with the
        // transcript, above any subagent blocks. The region's header row is
        // clickable (`toggle_live_region`), and `collect_headers`
        // (`chat_headers.rs`) mirrors its count so hit-rects stay aligned.
        // Below everything: the transient "the next request uses it" hints
        // of mid-turn `/model` picks and `/config` saves that still await
        // the runner's verdict (`pending_notice_lines`). They are UI, not
        // transcript: rendered only when the live region is (`include_live`),
        // so copy mode omits them, and gone once each receipt folds. No
        // block backs them, so `collect_headers` (block-indexed) correctly
        // ignores them.
        if include_live {
            out.extend(crate::model_session_switch::pending_notice_lines(self));
        }
        out
    }

    /// Non-animated flatten for callers that don't render (selection extract,
    /// scroll-counting, tests). Line counts match `flatten_with` exactly.
    pub fn flatten(&self) -> Vec<Line<'static>> {
        self.flatten_with(0, opencoder_core::message::now_ms())
    }

    /// True when the transcript's LAST rendered row is already blank —
    /// blank markers, or blocks that self-terminate with exactly one blank
    /// (StepGroup / Image / Plan; a Say only when its own body ends blank).
    /// Turn-boundary markers consult this so a boundary never stacks a second
    /// blank onto an output that already ends with one.
    pub(super) fn last_block_ends_blank(&self) -> bool {
        fn blank_line(l: &Line<'static>) -> bool {
            l.spans.iter().all(|s| s.content.trim().is_empty())
        }
        // 合并对且正文整块隐藏（单行 Say / 空正文）时，整对以自己的收尾
        // 空行结束：闭合是头部后的分隔空行，展开是 ladder 自带的尾部空
        // 行 —— 边界不得再叠加第二个空行。隔在阶梯与 Say 之间的 Subagent
        // 行由 `steps::render_order` 提到整对上方，不改变这个收尾（它们
        // 不再是最后一行）。流式中的 Say（rendered 尚空，同样判为 Hidden）
        // 沿用这一口径。
        if let Some(ChatBlock::Assistant { rendered, .. }) = self.blocks.last() {
            if step_render::merged_say_body_decision(rendered) == step_render::SayBody::Hidden
                && steps::group_before_say(&self.blocks, self.blocks.len() - 1).is_some()
            {
                return true;
            }
        }
        match self.blocks.last() {
            None => true,
            Some(ChatBlock::Marker(lines)) => lines.last().is_some_and(blank_line),
            // These blocks always end with their own trailing blank.
            Some(ChatBlock::StepGroup { .. })
            | Some(ChatBlock::Image { .. })
            | Some(ChatBlock::Plan { .. }) => true,
            Some(ChatBlock::User { rendered }) => rendered.last().is_some_and(blank_line),
            Some(ChatBlock::Assistant {
                raw,
                rendered,
                done,
            }) => {
                if *done {
                    rendered.last().is_some_and(blank_line)
                } else {
                    assistant_rows(raw)
                        .last()
                        .is_some_and(|l| l.trim().is_empty())
                }
            }
            _ => false,
        }
    }
}

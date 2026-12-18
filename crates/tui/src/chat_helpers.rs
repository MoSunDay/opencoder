use crate::chat::{ChatView, SUBAGENT_SUMMARY_COLS, TOOL_OUTPUT_LINES};
use crate::composer;
use crate::terminal_text::{sanitize_multiline, sanitize_single_line};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use opencoder_core::message::now_ms;

pub(crate) fn summarize(input: &serde_json::Value) -> String {
    // The full value is returned verbatim (trimmed); the transcript body
    // renders with `Paragraph::wrap(Wrap { trim: false })`, so the terminal
    // wraps long commands to its actual width. Never truncate here — an
    // 80-column cut hid the real command behind an ellipsis.
    match input {
        serde_json::Value::Object(m) => {
            for k in [
                "command",
                "path",
                "description",
                "pattern",
                "prompt",
                "question",
            ] {
                if let Some(s) = m.get(k).and_then(|v| v.as_str()) {
                    return sanitize_single_line(s.trim()).into_owned();
                }
            }
            sanitize_single_line(serde_json::to_string(input).unwrap_or_default().trim())
                .into_owned()
        }
        o => sanitize_single_line(serde_json::to_string(o).unwrap_or_default().trim()).into_owned(),
    }
}

/// Truncate `s` to at most `n` *display columns* (not characters), appending
/// an ellipsis when trimmed. Uses composer's width-aware truncation so CJK /
/// emoji text no longer overflows its visual budget.
pub(crate) fn short(s: &str, n: usize) -> String {
    composer::truncate_to_width(&sanitize_single_line(s.trim()), n)
}

/// One bounded row for a subagent card's summary, whatever its source: the
/// live `SubagentEnd.summary` preview (may still embed newlines) or a persisted
/// task `result` (multi-line, kilobytes). Single-lines the text and truncates
/// it to `SUBAGENT_SUMMARY_COLS` display columns, so a card is always exactly
/// one row and the header / line-accounting mirrors stay truthful.
pub(crate) fn subagent_summary_preview(s: &str) -> String {
    short(s, SUBAGENT_SUMMARY_COLS)
}

/// Captured tool-output rows for an expanded function call: sanitize, cap at
/// `TOOL_OUTPUT_LINES`, indent 2, style with `color`. Trailing blank lines are
/// dropped here so the single structural blank rendered after the output (the
/// `User:`-block parity separator) stays the ONLY trailing blank — outputs
/// that end in newlines must never grow extra separators. Interior blanks are
/// preserved.
pub(crate) fn tool_output_lines(text: &str, color: Color) -> Vec<Line<'static>> {
    let clean = sanitize_multiline(text);
    let mut rows: Vec<&str> = clean.lines().take(TOOL_OUTPUT_LINES).collect();
    while rows.last().is_some_and(|l| l.trim().is_empty()) {
        rows.pop();
    }
    rows.into_iter()
        .map(|l| Line::from(Span::styled(format!("  {l}"), Style::default().fg(color))))
        .collect()
}

/// Read the concatenated text content of all blocks (for testing).
pub fn block_text(view: &ChatView) -> String {
    view.flatten()
        .iter()
        .flat_map(|l| l.spans.iter())
        .map(|s| s.content.clone())
        .collect()
}

/// Append a styled duration span to the header. Running → live warn-color
/// timer; done → frozen muted timer (hidden when < 1s to avoid `0s` noise).
/// NOTE: now used only by Subagent headers — the per-call Tool inline timers
/// were removed; the bottom-border corner shows the whole-turn `[call cost]` timer instead.
pub(crate) fn push_duration_span(
    spans: &mut Vec<ratatui::text::Span<'static>>,
    started_at_ms: i64,
    elapsed_ms: Option<u64>,
    now_ms: i64,
) {
    use ratatui::style::Style;
    use ratatui::text::Span;
    let (dur_ms, color) = match elapsed_ms {
        Some(e) if e >= 1000 => (e, crate::theme::muted()),
        Some(_) => return,
        None => {
            let live = ((now_ms - started_at_ms).max(0)) as u64;
            (live, crate::theme::warn_color())
        }
    };
    spans.push(Span::raw(" "));
    spans.push(Span::styled(
        crate::fmt::format_run_duration(dur_ms),
        Style::default().fg(color),
    ));
}

/// Optimistic terminal state for a child the user just hard-cancelled from
/// its row button (`subagent_cancel`): mark its block done as `cancelled`
/// right away and - only when that flipped the block from running to done -
/// count it against `subagents_running`, exactly like the real
/// `SubagentEnd{cancelled}` frame would. That frame (which carries the same
/// `cancelled` summary) then finds the block already done: it only refreshes
/// the fields and leaves the running total alone. Returns whether the block
/// flipped (a view without that child is left untouched apart from the
/// defensive end marker).
impl ChatView {
    pub(crate) fn mark_subagent_cancelled(&mut self, id: &str) -> bool {
        let flipped = self.mark_subagent_done(id, false, true, "cancelled");
        if flipped {
            self.subagents_running = self.subagents_running.saturating_sub(1);
        }
        flipped
    }
}

/// Reconcile any subagent block left spinning because its `SubagentEnd` was
/// dropped under UI-channel saturation (`forward_event` uses lossy `try_send`
/// for non-delta lifecycle events). Marks such blocks interrupted so no
/// phantom "running" task outlives the turn - which would otherwise defeat
/// the mode-switch running-gate's contract (the gate consults `running` /
/// `subagents_running`, both cleared on `Done`, so an orphaned spinner would
/// let a Shift+Tab mode switch slip through with no interception). Mirrors the
/// resume/replay mapping of a stale `Running` DB row -> "(interrupted)".
impl ChatView {
    pub(crate) fn reconcile_orphaned_subagents(&mut self) {
        for b in &mut self.blocks {
            if let crate::chat::ChatBlock::Subagent {
                done,
                ok,
                cancelled,
                summary,
                view,
                started_at_ms,
                elapsed_ms,
                ..
            } = b
            {
                if !*done {
                    *done = true;
                    *ok = false;
                    *cancelled = false;
                    if summary.is_empty() {
                        *summary = "(interrupted)".to_string();
                    }
                    view.llm_round_started_at_ms = None;
                    view.frozen_round_ms = None;
                    // Same repair as mark_subagent_done: an orphaned child
                    // (parent cancelled/error while it streamed) leaves its
                    // Say open — finalize so the child view never shows raw.
                    view.finalize_assistant();
                    view.steer_items.clear();
                    *elapsed_ms = Some(((now_ms() - *started_at_ms).max(0)) as u64);
                }
            }
        }
        self.reconcile_orphaned_bg_shells();
    }
}

/// Add bash-command helper methods to [`ChatView`].
impl ChatView {
    /// Push a placeholder single-call `ChatBlock::StepGroup` for a `!cmd`
    /// execution, fully expanded through every ladder level (turn → step →
    /// function-call result) so the user sees the command running with its
    /// output. No pins are involved: disclosure is always user-controlled, so
    /// this is just the state the synthetic ladder is born with. Call
    /// [`finish_bash_tool`] to fill in the output without changing the
    /// user's disclosure state.
    pub(crate) fn push_bash_tool(&mut self, cmd: &str) {
        use crate::theme;
        use ratatui::style::{Modifier, Style};
        use ratatui::text::{Line, Span};
        self.finalize_assistant();
        self.flush_pending_thinking();
        self.blocks.push(crate::chat::ChatBlock::StepGroup {
            steps: vec![crate::chat::Step {
                thinking_raw: String::new(),
                thinking: Vec::new(),
                thinking_dirty: false,
                calls: vec![crate::chat::ToolCall {
                    id: format!("bash-{}", now_ms()),
                    header: Line::from(Span::styled(
                        format!("\u{25b8} {}", sanitize_single_line(cmd)),
                        Style::default()
                            .fg(theme::accent())
                            .add_modifier(Modifier::BOLD),
                    )),
                    output: Vec::new(),
                    started_at_ms: Some(now_ms()),
                    elapsed_ms: None,
                    expanded: true,
                }],
                open: true,
                calls_open: true,
                sealed: true,
            }],
            open: true,
            // Born fully open (user-openable) and NOT progress-armed: the
            // synthetic ladder is final history the moment it exists, and
            // streaming duty belongs to the TURN LIVE AREA tail — the call
            // row's own spinner span shows activity without duplicating it.
            progress_active: false,
        });
    }

    /// Fill the output of the most recent unfinished `bash-` tool call and
    /// record elapsed time. The ladder's disclosure state is left untouched;
    /// only user actions (including Ctrl+L) may close expanded content.
    pub(crate) fn finish_bash_tool(&mut self, output: &str) {
        use crate::theme;
        let ts = now_ms();
        let out = tool_output_lines(output, theme::muted());
        // Newest group holding an unfinished `bash-` call.
        let target = self.blocks.iter().enumerate().rev().find_map(|(gi, blk)| {
            if let crate::chat::ChatBlock::StepGroup { steps, .. } = blk {
                steps
                    .iter()
                    .enumerate()
                    .find_map(|(si, s)| {
                        s.calls
                            .iter()
                            .position(|c| c.id.starts_with("bash-") && c.elapsed_ms.is_none())
                            .map(|ci| (si, ci))
                    })
                    .map(|(si, ci)| (gi, si, ci))
            } else {
                None
            }
        });
        if let Some((gi, si, ci)) = target {
            if let crate::chat::ChatBlock::StepGroup {
                steps,
                progress_active,
                ..
            } = &mut self.blocks[gi]
            {
                let c = &mut steps[si].calls[ci];
                c.output = out;
                if let Some(started) = c.started_at_ms {
                    c.elapsed_ms = Some(((ts - started).max(0)) as u64);
                }
                *progress_active = false;
            }
        }
    }
}

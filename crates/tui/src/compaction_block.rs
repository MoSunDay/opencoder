//! Collapsible compaction-summary block: shared rendering + state helpers.
//! Extracted from `chat.rs` to keep that file under the size limit. Mirrors
//! the Thinking block — default collapsed, click-to-expand — with per-call
//! style (Thinking uses a dedicated pink header, Compaction uses a
//! dark-purple header + body).

use crate::chat::{ChatBlock, ChatView, CompactionHeader};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// Render a collapsible text block (used by both Thinking and Compaction).
///
/// When collapsed: a single header line showing the icon + label and a
/// `(N lines)` count summarizing how many lines are hidden.
/// When expanded: the header followed by each line indented 2 spaces.
/// `header_style` / `body_style` let callers pick their own palette —
/// Thinking uses a dedicated pink+BOLD header / muted body, Compaction uses
/// a dark-purple header + body. Click-to-expand is wired separately via the
/// hit-rect pipeline.
pub(crate) fn render_collapsible(
    icon: &str,
    label: &str,
    text: &str,
    collapsed: bool,
    header_style: Style,
    body_style: Style,
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    if collapsed {
        let n = text.lines().count();
        out.push(Line::from(Span::styled(
            format!("{icon} {label} ({n} lines)"),
            header_style,
        )));
    } else {
        out.push(Line::from(Span::styled(
            format!("{icon} {label}"),
            header_style,
        )));
        for l in text.lines() {
            out.push(Line::from(Span::styled(format!("  {l}"), body_style)));
        }
    }
    out
}

impl ChatView {
    /// Toggle collapse on the Compaction block at `block_idx` (mouse click).
    /// No-op if the index is out of range or not a Compaction block.
    pub fn toggle_compaction_at(&mut self, block_idx: usize) {
        if let Some(ChatBlock::Compaction { collapsed, .. }) = self.blocks.get_mut(block_idx) {
            *collapsed = !*collapsed;
        }
    }

    /// Append a streaming compaction delta. If the last block is a still-
    /// streaming Compaction block, append to its text; otherwise finalize any
    /// in-progress assistant block and open a fresh expanded streaming block.
    /// This mirrors `append_text_delta`/`TextDelta` so the summary is
    /// visible while the summarizing LLM call runs, not only after it finishes.
    pub(crate) fn open_compaction_streaming(&mut self, t: &str) {
        self.finalize_assistant();
        self.flush_pending_thinking();
        if let Some(ChatBlock::Compaction {
            text,
            streaming: true,
            ..
        }) = self.blocks.last_mut()
        {
            text.push_str(t);
            return;
        }
        self.blocks.push(ChatBlock::Compaction {
            text: t.to_string(),
            collapsed: false,
            streaming: true,
        });
    }

    /// Finalize the compaction block with the complete summary. If the last
    /// block is a streaming Compaction, overwrite its text while preserving
    /// its current disclosure state. A `TranscriptReset` rebuild immediately
    /// before this event may already have rendered the same summary as a
    /// replay twin (the reset carries the folded transcript whose head IS
    /// the summary message, and continued output can land after it, so the
    /// twin is not necessarily the last block): keep it as-is —
    /// same text, disclosure preserved — instead of stacking a duplicate.
    /// Otherwise create a fresh collapsed block (the streamed block was
    /// destroyed, e.g. by a `TranscriptReset` replay).
    pub(crate) fn finalize_compaction(&mut self, summary: &str) {
        self.finalize_assistant();
        let mut finalized = false;
        if let Some(ChatBlock::Compaction {
            text, streaming, ..
        }) = self.blocks.last_mut()
        {
            if *streaming {
                *text = summary.to_string();
                *streaming = false;
                finalized = true;
            }
        }
        if !finalized {
            let twin_already_rendered = self.blocks.iter().any(|b| {
                matches!(
                    b,
                    ChatBlock::Compaction {
                        text,
                        streaming: false,
                        ..
                    } if text == summary
                )
            });
            if !twin_already_rendered {
                self.blocks.push(ChatBlock::Compaction {
                    text: summary.to_string(),
                    collapsed: true,
                    streaming: false,
                });
            }
        }
        // The summary folds the pre-compaction history away: the subagent
        // runs recorded above it default to their collapsed `▸ subagents`
        // header rows from now on (runs started after the summary are
        // unaffected). A group-header click clears the fold.
        self.collapse_subagents_above_compaction();
    }

    /// Arm the compaction auto-fold: every subagent run ABOVE the newest
    /// `Compaction` block (`subagent_auto_fold_boundary`) renders its
    /// collapsed `▸ subagents` header row only. Pure flag flip — the runs it
    /// covers are resolved at render time, so the same flag stays correct
    /// when a transcript rebuild reorders records around the summary.
    pub(crate) fn collapse_subagents_above_compaction(&mut self) {
        self.subagents_auto_folded = true;
    }

    /// Index of the newest `Compaction` block, if any. The auto-fold
    /// (`subagents_auto_folded`) collapses subagent runs rendered BEFORE
    /// this boundary only; with no `Compaction` block in the view the fold
    /// covers nothing.
    pub(crate) fn subagent_auto_fold_boundary(&self) -> Option<usize> {
        self.blocks
            .iter()
            .rposition(|b| matches!(b, ChatBlock::Compaction { .. }))
    }

    /// Whether the auto-fold collapses the subagent run whose first block
    /// sits at `block_idx` — the flag armed AND a `Compaction` block exists
    /// below it. The view-wide `subagents_collapsed` (user choice) folds
    /// every run regardless and is checked separately by the render paths.
    pub(crate) fn subagent_run_auto_collapsed(&self, block_idx: usize) -> bool {
        self.subagents_auto_folded
            && self
                .subagent_auto_fold_boundary()
                .is_some_and(|at| block_idx < at)
    }

    /// True if the last block is a collapsed Compaction block — per-delta
    /// re-renders can be skipped while the compaction summary streams hidden.
    pub fn last_compaction_collapsed(&self) -> bool {
        matches!(
            self.blocks.last(),
            Some(ChatBlock::Compaction {
                collapsed: true,
                ..
            })
        )
    }

    /// Return each Compaction block's `(block_idx, header_line_idx)`, where
    /// `header_line_idx` is the index in `flatten()` of its header line.
    pub fn compaction_headers(&self) -> Vec<CompactionHeader> {
        self.collect_headers().2
    }
}

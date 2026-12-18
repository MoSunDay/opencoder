//! Background shell (`ChatBlock::BgShell`) state transitions, compaction-fold
//! header, and compact single-row rendering.
//!
//! Extracted from `chat.rs` so `chat.rs` stays under the 800-line cap while
//! giving background shells full parity with subagents (status counters,
//! orphan reconciliation, line accounting, and compaction auto-fold).

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use opencoder_core::message::now_ms;

use super::{
    push_duration_span, short, subagent_summary_preview, ChatBlock, ChatView,
    GROUP_ROW_CLOSED_PREFIX, SPINNER,
};
use crate::theme;

/// Collapsed header label for a contiguous run of pre-compaction `BgShell`
/// blocks above the newest `Compaction` block.
pub(crate) const BG_SHELL_GROUP_LABEL: &str = "bg shells";

/// Collapsed header row (`▸ bg shells`) emitted once per contiguous run of
/// auto-folded `ChatBlock::BgShell` blocks above the newest `Compaction` block.
pub(super) fn bg_shell_collapsed_header_line() -> Line<'static> {
    Line::from(Span::styled(
        format!("{GROUP_ROW_CLOSED_PREFIX}{BG_SHELL_GROUP_LABEL}"),
        Style::default()
            .fg(theme::info_color())
            .add_modifier(Modifier::BOLD),
    ))
}

/// Render a single expanded `ChatBlock::BgShell` row (compact one-liner):
/// `↳ bg [id] <cmd> <mark status> <dur>  <summary>`.
#[allow(clippy::too_many_arguments)]
pub(super) fn format_bg_shell_line(
    id: &str,
    command: &str,
    done: bool,
    ok: bool,
    cancelled: bool,
    exit_code: Option<i32>,
    summary: &str,
    started_at_ms: i64,
    elapsed_ms: Option<u64>,
    anim_tick: u32,
    now_ms_val: i64,
) -> Line<'static> {
    let (mark, mark_color, status_word) = if cancelled {
        ("\u{2298}", theme::muted(), "cancelled".to_string())
    } else if done {
        if ok {
            let code = exit_code.unwrap_or(0);
            ("\u{2714}", theme::ok_color(), format!("exit {code}"))
        } else {
            let label = match exit_code {
                Some(code) => format!("exit {code}"),
                None => "failed".to_string(),
            };
            ("\u{2718}", theme::err_color(), label)
        }
    } else {
        (
            SPINNER[(anim_tick as usize) % SPINNER.len()],
            theme::warn_color(),
            "running".to_string(),
        )
    };
    let mut spans = vec![
        Span::styled(
            "\u{2937} bg ",
            Style::default()
                .fg(theme::info_color())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("[{id}] "), Style::default().fg(theme::accent())),
        Span::styled(command.to_string(), Style::default().fg(theme::muted())),
        Span::raw(" "),
        Span::styled(
            format!("{mark} {status_word}"),
            Style::default().fg(mark_color),
        ),
    ];
    push_duration_span(&mut spans, started_at_ms, elapsed_ms, now_ms_val);
    if done && !summary.is_empty() {
        spans.push(Span::styled(
            format!("  {summary}"),
            Style::default().fg(if cancelled || ok {
                theme::muted()
            } else {
                theme::err_color()
            }),
        ));
    }
    Line::from(spans)
}

impl ChatView {
    /// Total live background items (subagents + background shells) used by
    /// mode-switch, compaction, and cancel gates.
    pub fn active_background_count(&self) -> u32 {
        self.subagents_running
            .saturating_add(self.bg_shells_running)
    }

    /// True when any subagent or background shell is currently running.
    pub fn has_live_background(&self) -> bool {
        self.active_background_count() > 0
    }

    /// Fold a `SessionEvent::BgShellStart` into the transcript and counters.
    pub(super) fn apply_bg_shell_start(&mut self, id: &str, command: &str, started_at_ms: i64) {
        self.finalize_assistant();
        self.flush_pending_thinking();
        if self
            .blocks
            .iter()
            .rev()
            .any(|b| matches!(b, ChatBlock::BgShell { id: bid, .. } if bid == id))
        {
            return;
        }
        self.bg_shells_running = self.bg_shells_running.saturating_add(1);
        self.bg_shells_total = self.bg_shells_total.saturating_add(1);
        self.blocks.push(ChatBlock::BgShell {
            id: id.to_string(),
            command: short(command, 80),
            done: false,
            ok: false,
            cancelled: false,
            exit_code: None,
            summary: String::new(),
            started_at_ms,
            elapsed_ms: None,
        });
    }

    /// Fold a `SessionEvent::BgShellEnd` into the matching `ChatBlock::BgShell`
    /// block (or push a completed fallback row if `BgShellStart` was missed).
    pub(super) fn apply_bg_shell_end(
        &mut self,
        id: &str,
        ok: bool,
        cancelled: bool,
        exit_code: Option<i32>,
        summary: &str,
        completed_at_ms: i64,
    ) {
        self.finalize_assistant();
        let preview = subagent_summary_preview(summary);
        if let Some(ChatBlock::BgShell {
            done,
            ok: bok,
            cancelled: bcan,
            exit_code: bexit,
            summary: bsum,
            started_at_ms,
            elapsed_ms,
            ..
        }) = self
            .blocks
            .iter_mut()
            .rev()
            .find(|b| matches!(b, ChatBlock::BgShell { id: bid, .. } if bid == id))
        {
            let flipped = !*done;
            *done = true;
            *bok = ok;
            *bcan = cancelled;
            *bexit = exit_code;
            *bsum = preview;
            let end_ms = if completed_at_ms > 0 {
                completed_at_ms
            } else {
                now_ms()
            };
            *elapsed_ms = Some(((end_ms - *started_at_ms).max(0)) as u64);
            if flipped {
                self.bg_shells_running = self.bg_shells_running.saturating_sub(1);
            }
            return;
        }
        self.bg_shells_total = self.bg_shells_total.saturating_add(1);
        self.blocks.push(ChatBlock::BgShell {
            id: id.to_string(),
            command: String::new(),
            done: true,
            ok,
            cancelled,
            exit_code,
            summary: preview,
            started_at_ms: completed_at_ms,
            elapsed_ms: Some(0),
        });
    }

    /// Reconcile any still-running `ChatBlock::BgShell` blocks at a terminal
    /// turn boundary (`Done` / `Error` / `TurnDone`) and zero `bg_shells_running`.
    pub(crate) fn reconcile_orphaned_bg_shells(&mut self) {
        self.bg_shells_running = 0;
        let now = now_ms();
        for b in &mut self.blocks {
            if let ChatBlock::BgShell {
                done,
                ok,
                cancelled,
                summary,
                started_at_ms,
                elapsed_ms,
                ..
            } = b
            {
                if !*done {
                    *done = true;
                    *ok = false;
                    *cancelled = true;
                    if summary.is_empty() {
                        *summary = "(interrupted)".to_string();
                    }
                    *elapsed_ms = Some(((now - *started_at_ms).max(0)) as u64);
                }
            }
        }
    }
}

//! Status bar rendering extracted from `render.rs` to respect the per-file
//! line cap. Draws the mode chip, context meter, task timer, and spinner.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::fmt as fmtmod;
use crate::theme;

/// Baseline subtracted from used/window for the `thr` percentage. Now that
/// tool-schema tokens are counted in `used` (via `sys_tokens_for`), keeping
/// this at 0 means the meter shows the true percentage of budget consumed.
pub(crate) const CONTEXT_BASELINE: u64 = 0;

/// Braille spinner frames shown while a task is running.
pub(crate) const SPINNER: [&str; 10] = [
    "\u{280b}", "\u{2819}", "\u{2839}", "\u{2838}", "\u{283c}", "\u{2834}", "\u{2826}", "\u{2827}",
    "\u{2807}", "\u{280f}",
];

/// Number of 100ms animation ticks in each visible/hidden status-dot phase.
/// A 500ms phase is noticeable without the urgent flicker of a 100ms phase.
const STATUS_DOT_PHASE_TICKS: u32 = 5;

/// Span for the leading status dot that precedes the mode chip. While running
/// the dot alternates every 500ms. Hidden phases use two spaces so the
/// `[act]`/`[sandbox]` chip never shifts horizontally. Idle (non-running) keeps
/// the dot steady in the chip colour (see [`theme::status_chip_fg`]).
fn status_dot(running: bool, anim_tick: u32, chip_fg: Color) -> Span<'static> {
    let hidden_phase = (anim_tick / STATUS_DOT_PHASE_TICKS) % 2 == 1;
    if running && hidden_phase {
        Span::raw("  ")
    } else {
        Span::styled("\u{25cf} ", Style::default().fg(chip_fg))
    }
}

/// Resolve the context size shown in `ctx (used/limit)`: the provider-truth
/// `total_tokens` of the latest completed round, verbatim. No local-estimate
/// fallback — before the first usage-carrying round (fresh session, or a
/// rebuild that replayed no usage) the status bar renders `—` and 0%.
pub(crate) fn resolve_ctx_used(real: Option<u64>) -> Option<u64> {
    real
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_status(
    f: &mut Frame,
    area: Rect,
    mode: &str,
    plan_skill_active: bool,
    running: bool,
    status: &str,
    anim_tick: u32,
    used: Option<u64>,
    compaction_threshold: u64,
    context_limit: u64,
    task_ms: u64,
) {
    render_status_with_bg(
        f,
        area,
        mode,
        plan_skill_active,
        running,
        status,
        anim_tick,
        used,
        compaction_threshold,
        context_limit,
        task_ms,
        0,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_status_with_bg(
    f: &mut Frame,
    area: Rect,
    mode: &str,
    plan_skill_active: bool,
    running: bool,
    status: &str,
    anim_tick: u32,
    used: Option<u64>,
    compaction_threshold: u64,
    context_limit: u64,
    task_ms: u64,
    bg_shells_running: u32,
) {
    let live_running = running || bg_shells_running > 0;
    // Mode dot + `[mode]` chip share one hue: the plain agent mapping, except
    // `act` lights up in the sandbox warn hue while the committed skill is
    // task-plan (see [`theme::status_chip_fg`]).
    let chip_fg = theme::status_chip_fg(mode, plan_skill_active);
    let mut spans = vec![
        Span::raw(" "),
        status_dot(live_running, anim_tick, chip_fg),
        Span::styled(format!("[{mode}]"), Style::default().fg(chip_fg)),
    ];

    let bar_pct = used
        .map(|u| fmtmod::context_percent(u, compaction_threshold, CONTEXT_BASELINE))
        .unwrap_or(0);
    let (meter, ctx_color) = theme::context_meter(bar_pct);
    spans.push(Span::raw(" \u{00b7} "));
    // Only the meter bar + percent value follow the semantic threshold colour.
    // The `thr` label and the `ctx (used/limit)` counts are ratio-to-total
    // context and use the bold bright-blue status label colour regardless of
    // how full the threshold meter is.
    spans.push(Span::styled(
        "thr ",
        Style::default()
            .fg(theme::status_label_color())
            .add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(
        format!("{meter} {bar_pct}% "),
        Style::default().fg(ctx_color),
    ));
    spans.push(Span::styled(
        format!(
            "ctx ({}/{})",
            used.map(fmtmod::format_tokens_compact)
                .unwrap_or_else(|| "\u{2014}".to_string()),
            fmtmod::format_tokens_compact(context_limit)
        ),
        Style::default()
            .fg(theme::status_label_color())
            .add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::raw("  "));

    // Task-state colour coding: the cumulative timer burns warn (orange)
    // while the task runs and turns muted (gray) once stopped — the same
    // running/done pairing as the subagent-header timers. Together with the
    // spinner (shown only while running) the status bar always mirrors the
    // task lifecycle; the next submitted requirement flips it back to warn.
    if bg_shells_running > 0 {
        spans.push(Span::styled(
            format!("bg: {bg_shells_running}"),
            Style::default()
                .fg(theme::warn_color())
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::raw("  "));
    }

    if task_ms > 0 {
        let timer_color = if live_running {
            theme::warn_color()
        } else {
            theme::muted()
        };
        spans.push(Span::styled(
            fmtmod::format_run_duration(task_ms),
            Style::default().fg(timer_color),
        ));
        spans.push(Span::raw("  "));
    }

    if running {
        let spin = SPINNER[(anim_tick as usize) % SPINNER.len()];
        spans.push(Span::styled(
            format!("{spin} {status}"),
            Style::default().fg(theme::warn_color()),
        ));
    } else if bg_shells_running > 0 {
        let spin = SPINNER[(anim_tick as usize) % SPINNER.len()];
        let label = if status.is_empty() {
            "bg running"
        } else {
            status
        };
        spans.push(Span::styled(
            format!("{spin} {label}"),
            Style::default().fg(theme::warn_color()),
        ));
    } else if !status.is_empty() {
        spans.push(Span::styled(
            format!("\u{00b7} {status}"),
            Style::default().fg(theme::muted()),
        ));
    }

    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

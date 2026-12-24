//! Ratatui rendering for the `/bg` fullscreen background shell view.

use opencoder_core::message::now_ms;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use super::{BgEntry, BgView};
use crate::theme;

const FOOTER_HINT: &str = "↑/↓ j/k 切换 · PgUp/PgDn 滚动 · r 刷新 · c 终止(二次确认) · Esc 关闭";
const EMPTY_HINT: &str = "当前会话没有后台执行的 shell（可通过 bash(background: true) 启动）";
const LOADING_HINT: &str = "正在加载当前会话的后台 shell 列表…";
const SPLIT_WIDTH_THRESHOLD: u16 = 90;

pub(crate) fn render(f: &mut Frame, area: Rect, view: &BgView) {
    if view.entries.is_empty() {
        let msg = if view.loading {
            LOADING_HINT
        } else {
            EMPTY_HINT
        };
        let mut lines = vec![
            Line::from(Span::styled(msg, Style::default().fg(theme::muted()))),
            Line::raw(""),
        ];
        if let Some(hint) = &view.status_hint {
            lines.push(Line::from(Span::styled(
                hint.clone(),
                Style::default().fg(theme::warn_color()),
            )));
            lines.push(Line::raw(""));
        }
        lines.push(Line::from(Span::styled(
            FOOTER_HINT,
            Style::default().fg(theme::muted()),
        )));
        let widget = Paragraph::new(lines)
            .block(theme::rounded_block("bg shells"))
            .wrap(Wrap { trim: false });
        f.render_widget(widget, area);
        view.last_detail_lines.set(0);
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(4), Constraint::Length(1)])
        .split(area);
    let body = rows[0];
    let footer = rows[1];

    let (list_area, detail_area) = if body.width >= SPLIT_WIDTH_THRESHOLD {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(36), Constraint::Percentage(64)])
            .split(body);
        (cols[0], cols[1])
    } else {
        let list_h = (view.entries.len() as u16 + 2).clamp(3, body.height.saturating_sub(4).max(3));
        let stacked = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(list_h), Constraint::Min(3)])
            .split(body);
        (stacked[0], stacked[1])
    };

    render_list(f, list_area, view);
    render_detail(f, detail_area, view);
    render_footer(f, footer, view);
}

fn render_list(f: &mut Frame, area: Rect, view: &BgView) {
    let now = now_ms();
    let max_cmd = area.width.saturating_sub(26).max(10) as usize;
    let items: Vec<ListItem> = view
        .entries
        .iter()
        .map(|entry| {
            let (glyph, color) = status_badge(&entry.status);
            let elapsed = format_elapsed(entry, now);
            let exit_part = entry
                .exit_code
                .map(|c| format!(" exit={c}"))
                .unwrap_or_default();
            let preview = truncate_single_line(&entry.command, max_cmd);
            ListItem::new(Line::from(vec![
                Span::styled(format!("{glyph} "), Style::default().fg(color)),
                Span::styled(
                    entry.bg_id.clone(),
                    Style::default()
                        .fg(theme::accent())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(" [{elapsed}{exit_part}] "),
                    Style::default().fg(theme::muted()),
                ),
                Span::raw(preview),
            ]))
        })
        .collect();

    let title = format!("bg shells ({})", view.entries.len());
    let list = List::new(items)
        .block(theme::rounded_block(&title))
        .highlight_style(theme::list_highlight());
    let mut state = ListState::default();
    state.select(Some(view.selected));
    f.render_stateful_widget(list, area, &mut state);
}

fn render_detail(f: &mut Frame, area: Rect, view: &BgView) {
    let inner_w = area.width.saturating_sub(2).max(1) as usize;
    let lines = build_detail_lines(view, inner_w);
    view.last_detail_lines.set(lines.len() as u32);
    let visible = area.height.saturating_sub(2).max(1) as usize;
    let shown: Vec<Line> = lines
        .into_iter()
        .skip(view.scroll as usize)
        .take(visible)
        .collect();
    let title = match view.selected_entry() {
        Some(e) => format!("detail · {}", e.bg_id),
        None => "detail".to_string(),
    };
    let detail = Paragraph::new(shown)
        .block(theme::rounded_block(&title))
        .wrap(Wrap { trim: false });
    f.render_widget(detail, area);
}

fn render_footer(f: &mut Frame, area: Rect, view: &BgView) {
    if area.height == 0 {
        return;
    }
    let line = if let Some(hint) = &view.status_hint {
        let color = if view.confirm_cancel_id.is_some() {
            theme::warn_color()
        } else {
            theme::accent()
        };
        Line::from(vec![
            Span::styled(
                hint.clone(),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  |  {FOOTER_HINT}"),
                Style::default().fg(theme::muted()),
            ),
        ])
    } else {
        Line::from(Span::styled(
            FOOTER_HINT,
            Style::default().fg(theme::muted()),
        ))
    };
    f.render_widget(Paragraph::new(line), area);
}

fn build_detail_lines(view: &BgView, width: usize) -> Vec<Line<'static>> {
    let Some(entry) = view.selected_entry() else {
        return Vec::new();
    };
    let now = now_ms();
    let (glyph, color) = status_badge(&entry.status);
    let exit_str = entry
        .exit_code
        .map(|c| c.to_string())
        .unwrap_or_else(|| "-".to_string());

    let mut lines = vec![
        Line::from(vec![
            Span::styled("状态: ", Style::default().fg(theme::muted())),
            Span::styled(
                format!("{glyph} {}", entry.status),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!(
                "   PID: {}   耗时: {}   Exit: {}",
                entry.pid,
                format_elapsed(entry, now),
                exit_str
            )),
        ]),
        Line::from(vec![
            Span::styled("目录: ", Style::default().fg(theme::muted())),
            Span::raw(if entry.workdir.is_empty() {
                "-".to_string()
            } else {
                entry.workdir.clone()
            }),
        ]),
        Line::from(vec![
            Span::styled("日志: ", Style::default().fg(theme::muted())),
            Span::raw(if entry.output_path.is_empty() {
                "-".to_string()
            } else {
                entry.output_path.clone()
            }),
        ]),
        Line::from(Span::styled(
            "命令:",
            Style::default()
                .fg(theme::accent())
                .add_modifier(Modifier::BOLD),
        )),
    ];
    for chunk in wrap_text(&entry.command, width) {
        lines.push(Line::raw(chunk));
    }
    lines.push(Line::raw(""));

    match view.output_cache.get(&entry.bg_id) {
        Some(chunk) => {
            let header = format!(
                "输出日志（共 {} 行，起始行 {}）:",
                chunk.total_lines,
                chunk.offset.max(1)
            );
            lines.push(Line::from(Span::styled(
                header,
                Style::default()
                    .fg(theme::accent())
                    .add_modifier(Modifier::BOLD),
            )));
            if chunk.content.is_empty() {
                lines.push(Line::from(Span::styled(
                    "(暂无输出)",
                    Style::default().fg(theme::muted()),
                )));
            } else {
                for raw in chunk.content.lines() {
                    lines.push(Line::raw(raw.to_string()));
                }
            }
        }
        None => {
            lines.push(Line::from(Span::styled(
                "输出日志（正在读取…按 r 可手动刷新）",
                Style::default().fg(theme::muted()),
            )));
        }
    }
    lines
}

fn status_badge(status: &str) -> (&'static str, ratatui::style::Color) {
    match status {
        "running" => ("●", theme::accent()),
        "completed" => ("✓", theme::ok_color()),
        "failed" => ("✗", theme::err_color()),
        "cancelled" => ("⊘", theme::warn_color()),
        _ => ("·", theme::muted()),
    }
}

fn format_elapsed(entry: &BgEntry, now: i64) -> String {
    let end = entry.completed_at.unwrap_or(now);
    let secs = end.saturating_sub(entry.started_at).max(0) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{}s", secs / 60, secs % 60)
    }
}

fn truncate_single_line(s: &str, max_chars: usize) -> String {
    let single: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max_chars {
        single
    } else {
        let head: String = single.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

fn wrap_text(s: &str, width: usize) -> Vec<String> {
    let w = width.max(8);
    let mut out = Vec::new();
    for line in s.lines() {
        if line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut count = 0usize;
        for ch in line.chars() {
            cur.push(ch);
            count += 1;
            if count >= w {
                out.push(std::mem::take(&mut cur));
                count = 0;
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

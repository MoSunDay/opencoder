//! Composer-area drawing (`render_composer`: prompt / input / follow label)
//! and the 1-row status chip shared by the mode-flash and copy-status
//! overlays, split out of `render.rs` to keep that file under the 800-line
//! cap. Private to `render`; tests reach both through `render`'s glob.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_composer(
    f: &mut Frame,
    area: Rect,
    input: &str,
    copy_mode: bool,
    scroll: u16,
    inner_w: u16,
    prompt_w: u16,
    pending_images: &[(String, String)],
    disabled: bool,
    plan_edit_mode: Option<&str>,
    edit_title: Option<&str>,
    top_title: &Line<'static>,
    wrap_plan: Option<&Rc<RefCell<WrapPlan>>>,
    hits: &mut MouseHits,
) {
    // Copy mode: undecorated input text — no block/border, no prompt
    // glyph, no attachment badge — so terminal-native selection spans
    // exactly the typed text (mirrors the body's clean view).
    if copy_mode {
        copy_mode::render_composer_clean(f, area, input, plan_edit_mode.is_some(), wrap_plan);
        return;
    }
    if disabled {
        let dim = Style::default()
            .fg(theme::muted())
            .add_modifier(Modifier::DIM);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(dim);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let hint = "subagent ended \u{2014} esc to return";
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("\u{276f} ", dim),
                Span::styled(hint, dim),
            ])),
            inner,
        );
        return;
    }
    let block = if let Some(label) = plan_edit_mode {
        let is_annotation = edit_title == Some("edit annotation");
        let border_fg = if is_annotation {
            theme::ok_color()
        } else {
            theme::warn_color()
        };
        let title_text = edit_title.unwrap_or("edit plan");
        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_fg))
            .title(format!(" {title_text} "))
            .title_bottom(Line::from(format!(" {label} ")).alignment(Alignment::Left));
        if is_annotation {
            block = block.title(
                theme::title_spans_colored(top_title, theme::ok_color())
                    .alignment(Alignment::Right),
            );
        }
        block
    } else {
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme::muted()))
    };
    let inner = block.inner(area);
    f.render_widget(block, area);
    // Attachment indicator: one badge line per pending image, each ending in
    // a clickable ✕ delete button (see `attach_badge`); the input area shifts
    // down by the number of badge lines actually rendered.
    let badge_rows = crate::attach_badge::render_attach_badge(f, inner, pending_images, hits);
    let inner_input = Rect::new(
        inner.x,
        inner.y + badge_rows,
        inner.width,
        inner.height.saturating_sub(badge_rows),
    );
    // Pre-split the input into visual rows using the SAME `wrap_rows` model the
    // cursor math derives from, then render each row as an explicit `Line`
    // WITHOUT ratatui's own `.wrap()`. This is the fix for cursor misalignment
    // after soft-wrapping: previously the renderer used ratatui word-wrap while
    // the cursor math used greedy char-wrap, so wrapped points diverged.
    let rows = composer::wrap_rows(input, inner_w, prompt_w);
    let chars: Vec<char> = input.chars().collect();
    let mut lines: Vec<Line> = Vec::new();
    for (ri, vr) in rows.iter().enumerate() {
        let mut spans: Vec<Span> = Vec::new();
        if ri == 0 {
            let prompt_color = if plan_edit_mode.is_some() {
                if edit_title == Some("edit annotation") {
                    theme::ok_color()
                } else {
                    theme::warn_color()
                }
            } else {
                theme::accent()
            };
            spans.push(Span::styled(
                "\u{276f} ",
                Style::default()
                    .fg(prompt_color)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if ri > 0 {
            spans.push(Span::raw(" ".repeat(prompt_w as usize)));
        }
        let text: String = chars[vr.start..vr.end].iter().collect();
        spans.push(Span::raw(text));
        lines.push(Line::from(spans));
    }
    f.render_widget(
        Paragraph::new(Text::from(lines)).scroll((scroll, 0)),
        inner_input,
    );
}

/// Render a 1-row chip (status bubble) at the top-right of the composer area.
/// Shared by the mode-flash and copy-status overlays so both use identical
/// positioning and layout. `bg` controls the background colour.
pub(crate) fn render_status_chip(f: &mut Frame, composer_area: Rect, text: &str, bg: Color) {
    let pad = 1u16;
    let text_w = composer::str_width(text) as u16;
    let chip_w = text_w.saturating_add(pad.saturating_mul(2));
    let avail = composer_area.width.saturating_sub(2);
    let w = chip_w.min(avail);
    let row = composer_area.y;
    let x = composer_area.x + composer_area.width.saturating_sub(w).saturating_sub(1);
    let chip_rect = Rect {
        x,
        y: row,
        width: w,
        height: 1,
    };
    f.render_widget(Clear, chip_rect);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(" {text} "),
            Style::default()
                .fg(Color::Black)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ))),
        chip_rect,
    );
}

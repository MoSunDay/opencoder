//! All TUI rendering functions — body, composer, status bar, popups, cursor.

use std::cell::RefCell;
use std::io::Stdout;
use std::rc::Rc;

use anyhow::Result;
use ratatui::backend::Backend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use ratatui::Terminal;

use crate::attach_badge::AttachDelBtn;
use crate::cache_salt_menu::CacheSaltMenu;
use crate::chat::ChatView;
use crate::command::CommandMenu;
use crate::copy_wrap::{WrapAwareBackend, WrapPlan};
use crate::keymap_menu::KeymapMenu;
use crate::menu::SkillMenu;
use crate::model_menu::ModelMenu;
use crate::queue_panel::QueueBtn;
use crate::render_viewport::ViewportCache;
use crate::task::TaskPicker;
use crate::theme;
use crate::{composer, copy_mode};

/// Production terminal type: the wrap-aware backend that lets copy mode
/// suppress `MoveTo` at display-only wrap boundaries (see `copy_wrap`).
pub(crate) type Term = Terminal<WrapAwareBackend<Stdout>>;

#[path = "render_status.rs"]
mod status_bar;
#[cfg(test)]
use status_bar::render_status;
use status_bar::render_status_with_bg;
#[path = "render_composer.rs"]
mod composer_area;
use composer_area::{render_composer, render_status_chip};
pub(crate) use status_bar::resolve_ctx_used;
pub(crate) use status_bar::SPINNER;

/// Mouse hit-targets exported by `render` for the event loop to test clicks
/// and wheel scrolls against. Recomputed every frame. The struct and the
/// button types live in `render_hits.rs` next to their recorders; re-exported
/// here so `crate::render::MouseHits` paths stay stable.
pub(crate) use hit_records::{
    CompactionBtn, LiveBtn, MouseHits, SubagentBtn, SubagentCancelBtn, SubagentGroupBtn,
    ThinkingBtn, ToolCallBtn, SUBAGENT_CANCEL_BTN_LABEL, SUBAGENT_CANCEL_BTN_LABEL_ARMED,
};
/// Geometry constants for the test fixtures that build a cancel button rect
/// by hand (mouse click tests live outside `render`).
#[cfg(test)]
pub(crate) use hit_records::{SUBAGENT_CANCEL_BTN_W, SUBAGENT_CANCEL_MIN_TEXT_W};

pub(crate) fn in_rect(r: Rect, col: u16, row: u16) -> bool {
    col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render<B: Backend + 'static>(
    terminal: &mut Terminal<B>,
    chat: &ChatView,
    input: &str,
    cursor_idx: usize,
    title: &Line<'static>,
    running: bool,
    _context_used: u64,
    _sys_tokens: u64,
    compaction_threshold: u64,
    context_limit: u64,
    status: &str,
    steer_items: &[(i64, String)],
    queue_items: &[(i64, String)],
    queue_collapsed: bool,
    scroll: &mut u32,
    follow: bool,
    queue_scroll: &mut u32,
    anim_tick: u32,
    now_ms: i64,
    mode_flash: Option<&str>,
    skill_menu: Option<&SkillMenu>,
    task_picker: Option<&TaskPicker>,
    command_menu: Option<&CommandMenu>,
    agent_menu: Option<&crate::agent_menu::AgentMenu>,
    model_menu: Option<&ModelMenu>,
    mcp_menu: Option<&crate::mcp_menu::McpMenu>,
    cli_menu: Option<&crate::cli_menu::CliMenu>,
    skill_toggle_menu: Option<&crate::skill_menu::SkillMenu>,
    cache_salt_menu: Option<&CacheSaltMenu>,
    keymap_menu: Option<&KeymapMenu>,
    question_menu: Option<&crate::question_menu::QuestionMenu>,
    hits: &mut MouseHits,
    viewport: &mut Option<ViewportCache>,
    shift_held: bool,
    copy_mode: bool,
    pending_images: &[(String, String)],
    input_disabled: bool,
    plan_edit_mode: Option<&str>,
    edit_title: Option<&str>,
    tail_ms: u64,
    task_ms: u64,
    is_top_level: bool,
    display_mode: &str,
    plan_skill_active: bool,
    notepad: Option<&crate::notepad::NotepadView>,
    subtask_view: Option<&crate::subtask_detail::SubtaskView>,
) -> Result<()> {
    crate::boot_clock::note_first_frame();
    let wrap_plan = crate::copy_wrap::frame_plan(terminal, copy_mode);
    terminal.draw(|f| {
        let area = f.area();
        if let Some(plan) = &wrap_plan {
            plan.borrow_mut().term_width = area.width;
        }
        // When notepad is open it takes the whole terminal (fullscreen file
        // viewer/editor): render tree+editor over the entire frame, clear
        // every chat hit-target so no stale rect survives from the previous
        // chat frame, and skip all chat rendering below (body/composer/status).
        if let Some(sv) = subtask_view {
            // Fullscreen `/subtasks` detail view: same takeover contract as
            // the notepad (whole frame owned, every chat hit-target cleared,
            // body/composer/status skipped below).
            clear_chat_hits(hits);
            crate::subtask_detail::render_detail(f, area, sv);
            return;
        }
        if let Some(np) = notepad {
            clear_chat_hits(hits);
            // Copy mode: undecorated fullscreen editor text — no tree
            // panel, no border, no line-number gutter — so native
            // selection spans pure file text (see copy_mode::render_clean
            // for the body's counterpart).
            if copy_mode {
                crate::copy_mode::render_notepad_clean(f, area, np, wrap_plan.as_ref());
            } else {
                crate::notepad::render_top(f, area, np);
            }
            return;
        }
        let draw_area = area;
        // Ratatui resets the next diff buffer after every completed draw, and
        // the persistent widgets below cover their full rectangles. Do not
        // clear the entire frame here: that adds an O(viewport cells) pass to
        // the hot path without fixing terminal-side partial-frame exposure.
        // The normal ratatui diff overwrites every changed or vacated cell.
        // Steady-state frames never clear; lifecycle transitions and the
        // explicit force-redraw command own isolated physical clears.
        let prompt_w = 2u16;
        let inner_w = draw_area.width.saturating_sub(2);
        let input_rows = composer::display_rows(input, inner_w, prompt_w).max(2);
        let plan_active = plan_edit_mode.is_some();
        // The attachment badge consumes one inner line per pending image,
        // capped by the composer's minimum height so the input area is never
        // squeezed away; must mirror the plan editor filter applied at the
        // render_composer call site below.
        let badge_h: u16 = if !plan_active {
            (pending_images.len() as u16).min((draw_area.height / 3).saturating_sub(2))
        } else {
            0
        };
        let pending = steer_items.len() + queue_items.len();
        // Folded queue panel: zero height, same as plan mode; the fold glyph
        // on the body's bottom border keeps the fold reachable (pending > 0).
        let queue_h = if plan_active || queue_collapsed {
            0
        } else if pending > 0 {
            pending.min(3) as u16
        } else {
            0
        };
        // Fold glyph state for the body's `[tok cost]` corner: only while
        // something is pending and plan mode is off; `Some(collapsed?)`.
        let queue_fold = (!plan_active && pending > 0).then_some(queue_collapsed);
        let skill_h = if plan_active {
            0
        } else if skill_menu.is_some() {
            8
        } else {
            0
        };
        let composer_h = if plan_active {
            draw_area.height.saturating_sub(queue_h + skill_h + 1)
        } else {
            (input_rows + 2 + badge_h).min(draw_area.height / 3)
        };
        let composer_inner_h = composer_h.saturating_sub(2).max(1);
        let (cur_row, _cur_col) = composer::cursor_row_col(input, cursor_idx, inner_w, prompt_w);
        // The badge steals one visible inner line, so subtract it from the
        // usable text height for both scroll bounds.
        let text_h = composer_inner_h.saturating_sub(badge_h).max(1);
        let max_scroll = input_rows.saturating_sub(text_h);
        let composer_scroll = (cur_row as u16)
            .saturating_sub(text_h.saturating_sub(1))
            .min(max_scroll);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                if plan_active {
                    Constraint::Length(0)
                } else {
                    Constraint::Min(3)
                },
                Constraint::Length(queue_h),
                Constraint::Length(skill_h),
                Constraint::Length(composer_h),
                Constraint::Length(1),
            ])
            .split(draw_area);

        let mut ci = 0;
        hits.queue_btns.clear();
        hits.attach_del_btns.clear();
        hits.thinking_btns.clear();
        hits.subagent_btns.clear();
        hits.subagent_group_btns.clear();
        hits.tool_call_btns.clear();
        hits.compaction_btns.clear();
        hits.live_btns.clear();
        hits.subagent_cancel_btns.clear();
        hits.keymap_btns.clear();
        hits.queue_toggle_btn = None;
        if !plan_active {
            render_body(
                f,
                chunks[ci],
                chat,
                title,
                scroll,
                follow,
                anim_tick,
                now_ms,
                &mut hits.body,
                &mut hits.jump_btn,
                &mut hits.top_btn,
                &mut hits.thinking_btns,
                &mut hits.subagent_btns,
                &mut hits.subagent_group_btns,
                &mut hits.tool_call_btns,
                &mut hits.compaction_btns,
                &mut hits.live_btns,
                &mut hits.subagent_cancel_btns,
                viewport,
                is_top_level,
                tail_ms,
                copy_mode,
                wrap_plan.as_ref(),
                queue_fold,
                &mut hits.queue_toggle_btn,
            );
            // Expose cached total_rows for scroll-wheel clamping.
            hits.total_rows = viewport.as_ref().map_or(0, |v| v.total_rows());
        }
        ci += 1;
        // Clamp a stale queue scroll every frame (entries deleted/consumed
        // since the last interaction shrink the panel) — same pattern as the
        // body `total_rows` clamp in `render_body`.
        hits.queue_panel = None;
        if queue_h > 0 {
            hits.queue_panel = Some(chunks[ci]);
            hits.queue_total = pending;
            let max_scroll = pending.saturating_sub(queue_h as usize);
            *queue_scroll = (*queue_scroll as usize).min(max_scroll) as u32;
            crate::queue_panel::render_queue_panel(
                f,
                chunks[ci],
                steer_items,
                queue_items,
                *queue_scroll,
                &mut hits.queue_btns,
            );
        }
        ci += 1;
        if skill_h > 0 {
            if let Some(menu) = skill_menu {
                crate::menu::render_skill_in_rect(f, chunks[ci], menu);
            }
        }
        ci += 1;
        render_composer(
            f,
            chunks[ci],
            input,
            copy_mode,
            composer_scroll,
            inner_w,
            prompt_w,
            if plan_edit_mode.is_some() {
                &[]
            } else {
                pending_images
            },
            input_disabled,
            plan_edit_mode,
            edit_title,
            title,
            wrap_plan.as_ref(),
            hits,
        );
        let composer_area = chunks[ci];
        ci += 1;
        let used = resolve_ctx_used(chat.real_context_tokens);
        render_status_with_bg(
            f,
            chunks[ci],
            display_mode,
            plan_skill_active,
            running,
            status,
            anim_tick,
            used,
            compaction_threshold,
            context_limit,
            task_ms,
            chat.bg_shells_running,
        );

        popups::render_popups(
            f,
            area,
            composer_area.y,
            hits,
            task_picker,
            command_menu,
            agent_menu,
            model_menu,
            mcp_menu,
            cli_menu,
            skill_toggle_menu,
            cache_salt_menu,
            keymap_menu,
            question_menu,
        );
        if let Some(text) = mode_flash {
            // Warn hue for the plan (read-only) side of the family: the
            // agent-switch flash "→ plan mode" and the plan-text editor
            // flash "→ edit plan" (the editor is entered from the plan
            // agent). Every other flash (busy hint, "→ act mode") = accent.
            let is_plan = crate::frame::is_warn_flash(text);
            render_status_chip(f, composer_area, text, theme::mode_flash_bg(is_plan));
        }
        if shift_held {
            render_status_chip(f, composer_area, "Shift+drag: select", theme::warn_color());
        }
        if copy_mode {
            render_status_chip(
                f,
                composer_area,
                if plan_edit_mode.is_some() {
                    "COPY MODE: Ctrl+G/Esc"
                } else {
                    "COPY: ↑↓ PgUp/PgDn · Ctrl+G/Esc"
                },
                theme::warn_color(),
            );
        }
        // Popups that own an editable text field (/cli form + content
        // dialog, /mcp form, /model, question) place the terminal cursor
        // themselves; the composer cursor must not override theirs — the
        // last `set_cursor_position` in a frame wins.
        if !input_disabled
            && !copy_mode
            && model_menu.is_none()
            && question_menu.is_none()
            && cli_menu.is_none()
            && mcp_menu.is_none()
            && skill_toggle_menu.is_none()
        {
            let position = composer::cursor_screen_position(
                composer_area.x,
                composer_area.y,
                input,
                cursor_idx,
                inner_w,
                prompt_w,
                composer_scroll,
                badge_h,
            );
            f.set_cursor_position(position);
        }
    })?;
    Ok(())
}

/// Clear every chat hit-target so no stale rect survives a fullscreen
/// takeover frame (notepad / subtask detail view own the whole terminal).
fn clear_chat_hits(hits: &mut MouseHits) {
    hits.body = None;
    hits.jump_btn = None;
    hits.top_btn = None;
    hits.queue_toggle_btn = None;
    hits.queue_panel = None;
    hits.queue_total = 0;
    hits.total_rows = 0;
    hits.queue_btns.clear();
    hits.attach_del_btns.clear();
    hits.thinking_btns.clear();
    hits.subagent_btns.clear();
    hits.subagent_group_btns.clear();
    hits.tool_call_btns.clear();
    hits.compaction_btns.clear();
    hits.live_btns.clear();
    hits.subagent_cancel_btns.clear();
    hits.keymap_btns.clear();
}

/// Render the chat body block: bordered transcript viewport with the
/// `[tok cost]` bottom-left corner, scrollbar, follow / top-jump arrows and
/// every clickable header's hit rect. `queue_fold` carries the queued/steer
/// list's fold glyph state (`Some(collapsed?)` — see
/// `theme::rounded_block_line_tok`); `queue_toggle_btn` receives the 3-column
/// click target over that glyph on the bottom border, only while the glyph
/// is painted.
#[allow(clippy::too_many_arguments)]
fn render_body(
    f: &mut Frame,
    area: Rect,
    chat: &ChatView,
    title: &Line<'static>,
    scroll: &mut u32,
    follow: bool,
    anim_tick: u32,
    now_ms: i64,
    body_out: &mut Option<Rect>,
    jump_btn: &mut Option<Rect>,
    top_btn: &mut Option<Rect>,
    thinking_btns: &mut Vec<ThinkingBtn>,
    subagent_btns: &mut Vec<SubagentBtn>,
    subagent_group_btns: &mut Vec<SubagentGroupBtn>,
    tool_call_btns: &mut Vec<ToolCallBtn>,
    compaction_btns: &mut Vec<CompactionBtn>,
    live_btns: &mut Vec<LiveBtn>,
    subagent_cancel_btns: &mut Vec<SubagentCancelBtn>,
    viewport: &mut Option<ViewportCache>,
    is_top_level: bool,
    tail_ms: u64,
    copy_mode: bool,
    wrap_plan: Option<&Rc<RefCell<WrapPlan>>>,
    queue_fold: Option<bool>,
    queue_toggle_btn: &mut Option<Rect>,
) {
    *body_out = Some(area);
    *queue_toggle_btn = None;
    // Copy mode: undecorated full-width view for terminal-native selection.
    if copy_mode {
        crate::copy_mode::render_clean(
            f, area, chat, scroll, follow, anim_tick, now_ms, viewport, wrap_plan,
        );
        return;
    }
    let block = theme::rounded_block_line_tok(
        title,
        chat.tokens_total,
        area.width,
        tail_ms,
        chat.subtask_done,
        chat.subtask_total,
        queue_fold,
    );
    // Fold-glyph click target: the three columns over ` > ` / ` ▸ ` on the
    // bottom border (the title starts right after the left corner). The
    // glyph is only registered when it is actually painted — the whole
    // bottom label, glyph included, is dropped when it does not fit.
    if queue_fold.is_some() && theme::tok_label_fits(area.width, chat.tokens_total, true) {
        *queue_toggle_btn = Some(Rect::new(
            area.x.saturating_add(1),
            area.bottom().saturating_sub(1),
            3,
            1,
        ));
    }
    let inner = block.inner(area);
    let text_w = inner.width.saturating_sub(1);

    // B5: degenerate width guard (1x1 terminal panics).
    if text_w == 0 {
        f.render_widget(block, area);
        return;
    }

    // Empty session: in-body tutorial; vanishes once the first block lands.
    if is_top_level && chat.blocks.is_empty() && !chat.submitted {
        f.render_widget(block, area);
        if chat.remote {
            crate::welcome::render_remote_tutorial_in_body(f, inner);
        } else {
            crate::welcome::render_tutorial_in_body(f, inner);
        }
        return;
    }

    // A1: build/refresh the viewport cache (first frame, body refresh,
    // width change, or leaving copy mode — the copy-mode cache omits the
    // turn live region) — O(visible_h) per frame. Needs only `text_w`, so
    // it is built before any content-area splitting.
    match viewport.as_mut() {
        Some(cache) if cache.is_fresh(chat, text_w, true) => {}
        Some(cache) => cache.refresh_for_mode(chat, text_w, anim_tick, now_ms, true),
        None => *viewport = Some(ViewportCache::build(chat, text_w, anim_tick, now_ms)),
    }
    let cache = viewport.as_ref().unwrap();
    let total_rows = cache.total_rows();
    // The cache carries the transcript AND the turn live region (emitted
    // by flatten right below the running ladder) — ONE scroll window, one
    // scrollbar; never truncated (scrolling up reveals the live start).
    let visible_h = inner.height as usize;

    let max_rows = total_rows.saturating_sub(visible_h);
    if follow {
        *scroll = max_rows as u32;
    }
    *scroll = (*scroll as usize).min(max_rows) as u32;
    let scroll_y = *scroll as usize;

    // Content rows visible in THIS window — hit-rects exist only there
    // (the live region's DETAIL rows carry no click targets; its header
    // row does — recorded below like every other header).
    let content_vis = visible_h.min(total_rows.saturating_sub(scroll_y));

    // Record click hit-rects using cached row offsets — O(headers), not O(n).
    hit_records::record_thinking_hits(
        chat,
        cache,
        text_w,
        scroll_y,
        content_vis,
        inner.x,
        inner.y,
        thinking_btns,
    );
    hit_records::record_subagent_hits(
        chat,
        cache,
        text_w,
        scroll_y,
        content_vis,
        inner.x,
        inner.y,
        subagent_btns,
    );
    hit_records::record_subagent_group_hits(
        chat,
        cache,
        text_w,
        scroll_y,
        content_vis,
        inner.x,
        inner.y,
        subagent_group_btns,
    );
    hit_records::record_tool_call_hits(
        chat,
        cache,
        text_w,
        scroll_y,
        content_vis,
        inner.x,
        inner.y,
        tool_call_btns,
    );
    hit_records::record_compaction_hits(
        chat,
        cache,
        text_w,
        scroll_y,
        content_vis,
        inner.x,
        inner.y,
        compaction_btns,
    );
    hit_records::record_live_hits(
        chat,
        cache,
        text_w,
        scroll_y,
        content_vis,
        inner.x,
        inner.y,
        live_btns,
    );
    hit_records::record_subagent_cancel_hits(
        chat,
        cache,
        text_w,
        scroll_y,
        content_vis,
        inner.x,
        inner.y,
        subagent_cancel_btns,
    );

    f.render_widget(block, area);
    let content_area = Rect {
        height: inner.height,
        width: text_w,
        ..inner
    };

    // A1: Virtualization over the unified window — slice only the visible
    // rows from the cached lines (transcript + live region alike).
    let mut top_skip = 0usize;
    let mut window_lines: Vec<Line<'static>> = Vec::new();
    if content_vis > 0 {
        let (start, end, skip) = cache.visible_window(scroll_y, content_vis);
        top_skip = skip;
        window_lines = cache.lines()[start..end].to_vec();
    }
    let para = Paragraph::new(window_lines).wrap(Wrap { trim: false });
    f.render_widget(para.scroll((top_skip as u16, 0)), content_area);
    // Painted after the paragraph so the strip wins the cells; the hit
    // rects recorded above come from the same geometry.
    draw_subagent_cancel_btns(f, subagent_cancel_btns);

    if total_rows > visible_h {
        draw_scrollbar(f, inner, total_rows, visible_h, scroll_y);
    }

    // Follow indicator on the body's bottom-border row, right-aligned.
    let (label, style) = if follow {
        (
            " \u{8ddf}\u{968f}\u{4e2d}\u{2026} ",
            Style::default().fg(theme::accent()),
        )
    } else {
        (
            "    \u{2b07}    ",
            Style::default()
                .fg(theme::warn_color())
                .add_modifier(Modifier::BOLD),
        )
    };
    let disp_w: u16 = label.chars().map(composer::char_width).sum::<usize>() as u16;
    let lbl_w = disp_w.min(area.width);
    let lbl_rect = Rect::new(
        area.right().saturating_sub(1).saturating_sub(lbl_w),
        area.bottom().saturating_sub(1),
        lbl_w,
        1,
    );
    f.render_widget(
        Paragraph::new(Line::from(vec![Span::styled(label, style)])),
        lbl_rect,
    );
    *jump_btn = if follow { None } else { Some(lbl_rect) };

    // Top-jump arrow on the body's top-border row, right-aligned. Shown only
    // when scrolled past the top (there is somewhere to scroll up to). Unlike
    // the bottom follow/jump indicator this carries no label — click to jump
    // straight to the very first row.
    if scroll_y > 0 {
        let top_label = "    \u{2b06}    ";
        let top_style = Style::default()
            .fg(theme::warn_color())
            .add_modifier(Modifier::BOLD);
        let top_w: u16 = top_label.chars().map(composer::char_width).sum::<usize>() as u16;
        let top_w = top_w.min(area.width);
        let top_rect = Rect::new(
            area.right().saturating_sub(1).saturating_sub(top_w),
            area.y,
            top_w,
            1,
        );
        f.render_widget(
            Paragraph::new(Line::from(vec![Span::styled(top_label, top_style)])),
            top_rect,
        );
        *top_btn = Some(top_rect);
    }
}

/// Paint the ` ✕ cancel ` label over each recorded subagent cancel rect —
/// the same overlay technique as the follow / top-jump arrows: a one-row
/// Paragraph exactly as wide as its rect, so every cell is overwritten. An
/// armed button (first click of the two-click confirm) swaps in the equally
/// wide ` ✕ again? ` label; the rect never changes.
fn draw_subagent_cancel_btns(f: &mut Frame, btns: &[SubagentCancelBtn]) {
    let style = Style::default()
        .fg(theme::warn_color())
        .add_modifier(Modifier::BOLD);
    for btn in btns {
        let label = if btn.armed {
            SUBAGENT_CANCEL_BTN_LABEL_ARMED
        } else {
            SUBAGENT_CANCEL_BTN_LABEL
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![Span::styled(label, style)])),
            btn.rect,
        );
    }
}

/// Manual scrollbar with correct thumb positioning (ratatui's
/// `ScrollbarState` inflates the denominator, parking the thumb mid-track).
fn draw_scrollbar(
    f: &mut Frame,
    inner: Rect,
    total_rows: usize,
    visible_h: usize,
    scroll_y: usize,
) {
    crate::scrollbar::draw(
        f,
        inner,
        total_rows,
        visible_h,
        scroll_y,
        theme::muted(),
        theme::subtle(),
    );
}

#[path = "render_hits.rs"]
mod hit_records;
#[path = "render_popups.rs"]
mod popups;
#[cfg(test)]
#[path = "render_tests/mod.rs"]
mod tests;

#[cfg(test)]
#[path = "render_clear_tests.rs"]
mod clear_tests;

/// Fullscreen `/bg` takeover: clears stale chat hit-targets and renders the
/// background shell detail view over the full terminal area.
pub(crate) fn render_fullscreen_bg<B: Backend + 'static>(
    terminal: &mut Terminal<B>,
    hits: &mut MouseHits,
    bg_view: &crate::bg_detail::BgView,
) -> Result<()> {
    crate::boot_clock::note_first_frame();
    terminal.draw(|f| {
        clear_chat_hits(hits);
        crate::bg_detail::render_detail(f, f.area(), bg_view);
    })?;
    Ok(())
}

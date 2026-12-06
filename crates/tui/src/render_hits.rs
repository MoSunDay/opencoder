//! Hit-rect recording for clickable block headers, extracted from `render.rs`
//! to keep `render.rs` under the file-size limit. Each function walks the
//! cached viewport layout to map a header's flat line index to an on-screen
//! row, then records a one-cell-tall click target.
//!
//! The `MouseHits` aggregate and the button types live here too (also
//! extracted from `render.rs`); `render.rs` re-exports them so
//! `crate::render::MouseHits` paths stay stable.

use super::*;

/// Mouse hit-targets exported by `render` for the event loop to test clicks
/// and wheel scrolls against. Recomputed every frame.
#[derive(Default)]
pub(crate) struct MouseHits {
    pub jump_btn: Option<Rect>,
    pub top_btn: Option<Rect>,
    /// Bottom-border 3-column rect over the queued/steer list's fold glyph
    /// (` > ` / ` ▸ `) left of the `[tok cost]` corner title; clicking it
    /// toggles `ChatView::queue_collapsed`. Registered in BOTH fold states,
    /// only on frames where the glyph is actually painted (pending > 0, plan
    /// mode off, label fits) — otherwise `None`.
    pub queue_toggle_btn: Option<Rect>,
    pub body: Option<Rect>,
    /// Queue/steer panel area (Some while the panel is visible), used by the
    /// scroll-wheel handler to scroll the panel instead of the body.
    pub queue_panel: Option<Rect>,
    /// Cached total pending entries (steer + queue) from the last render.
    /// Mirrors `total_rows` for the body: lets the wheel handler clamp the
    /// queue scroll without re-deriving the panel contents.
    pub queue_total: usize,
    pub queue_btns: Vec<QueueBtn>,
    /// Clickable ✕ delete buttons on pending-image attachment badges; one
    /// per attachment row, recomputed every frame.
    pub attach_del_btns: Vec<AttachDelBtn>,
    /// Clickable Thinking-block header rows; clicking toggles collapse.
    /// One entry per Thinking block currently visible in the body viewport.
    pub thinking_btns: Vec<ThinkingBtn>,
    /// Clickable Subagent-block rows; clicking enters that subagent's view
    /// (ctx-switch). Present only while the view's subagent groups are
    /// expanded — collapsed, the rows are not rendered (only the group
    /// header is, see `subagent_group_btns`).
    pub subagent_btns: Vec<SubagentBtn>,
    /// Clickable `> subagents` / `▸ subagents` GROUP header rows (one per
    /// maximal contiguous run of Subagent blocks, present in BOTH disclosure
    /// states); one per run currently visible in the body viewport. Clicking
    /// toggles every run of the focused view between its rows and the
    /// collapsed header-only shape.
    pub subagent_group_btns: Vec<SubagentGroupBtn>,
    /// Clickable rows inside `StepGroup` blocks — turn, step, and each open
    /// step's function-call rows, in render order.
    pub tool_call_btns: Vec<ToolCallBtn>,
    /// Clickable Compaction-block header rows; clicking toggles collapse.
    pub compaction_btns: Vec<CompactionBtn>,
    /// Clickable TURN LIVE REGION header rows (`> streaming` / `▸ streaming`); one
    /// per running group currently visible in the body viewport. Clicking
    /// toggles the region between its detail rows and the collapsed header.
    pub live_btns: Vec<LiveBtn>,
    /// Right-aligned ` ✕ cancel ` buttons overlaid on RUNNING Subagent-block
    /// rows (one per visible running row, recomputed every frame). Keyed by
    /// the child's `call_id` — the key of its hard-cancel token in the
    /// worker's child-cancel registry — so a click cancels exactly that child.
    pub subagent_cancel_btns: Vec<SubagentCancelBtn>,
    pub keymap_btns: Vec<Rect>,
    /// Cached total content rows from the last render_body call. Used by
    /// the scroll-wheel handler to clamp scroll without re-flattening.
    pub total_rows: usize,
}

/// A clickable Thinking-block header. `block_idx` indexes `ChatView::blocks`;
/// `rect` is the on-screen row of the header line.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ThinkingBtn {
    pub block_idx: usize,
    pub rect: Rect,
}

/// A clickable Subagent-block row; `block_idx` indexes `ChatView::blocks`
/// and clicking the row enters that subagent's view (ctx-switch).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SubagentBtn {
    pub block_idx: usize,
    pub rect: Rect,
}

/// A clickable `> subagents` / `▸ subagents` GROUP header row (the one row
/// every maximal contiguous run of Subagent blocks opens with). Clicking
/// toggles every run of the focused view between its rows and the collapsed
/// header-only shape (`ChatView::toggle_subagents`) — clearing the
/// compaction auto-fold, so the runs above the newest `Compaction` block
/// follow the explicit choice from then on — without entering a subagent.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SubagentGroupBtn {
    pub rect: Rect,
}

/// A clickable row inside a `StepGroup`'s ladder. `call_idx` is the FLAT
/// index into the group's visible rows (turn row, step rows, function-call
/// rows in render order — the same walk
/// `collect_headers` and `visible_targets` enumerate); clicking toggles that
/// turn / step / single call's result.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToolCallBtn {
    pub block_idx: usize,
    pub call_idx: usize,
    pub rect: Rect,
}

/// A clickable TURN LIVE REGION header row (`> streaming` / `▸ streaming`, the first
/// row the region emits below the running ladder). Clicking toggles the
/// region between its detail rows and the collapsed header-only shape
/// (`ChatView::toggle_live_region`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct LiveBtn {
    pub rect: Rect,
}

/// The ` ✕ cancel ` button overlaid on a running Subagent-block row's right
/// edge. `call_id` is the child's id (the key of its hard-cancel token in the
/// worker's child-cancel registry); `rect` spans exactly the painted label.
/// `armed` marks the first click of the two-click confirm
/// (`subagent_cancel::armed_for`): the same rect then paints
/// `SUBAGENT_CANCEL_BTN_LABEL_ARMED` instead - a label swap only, never a
/// wider target.
#[derive(Clone, Debug)]
pub(crate) struct SubagentCancelBtn {
    pub call_id: String,
    pub rect: Rect,
    pub armed: bool,
}

/// Label of the subagent cancel button; its display width is the button's
/// rect width (`SUBAGENT_CANCEL_BTN_W`), flush with the body's right text
/// edge so the paragraph over it overwrites every cell of the rect.
pub(crate) const SUBAGENT_CANCEL_BTN_LABEL: &str = " \u{2715} cancel ";

/// Label of the ARMED button (second click inside the window cancels): swaps
/// into the very same rect, so it is exactly `SUBAGENT_CANCEL_BTN_W` (10)
/// display cells wide like the plain label.
pub(crate) const SUBAGENT_CANCEL_BTN_LABEL_ARMED: &str = " \u{2715} again? ";

/// Cell width of `SUBAGENT_CANCEL_BTN_LABEL`.
pub(crate) const SUBAGENT_CANCEL_BTN_W: u16 = 10;

/// Minimum body text width that still leaves readable row text left of the
/// button; narrower bodies neither paint nor record a cancel button.
pub(crate) const SUBAGENT_CANCEL_MIN_TEXT_W: u16 = 30;

/// Populate `out` with one `ThinkingBtn` per Thinking-block header line that is
/// currently visible inside the body viewport. Uses the cached viewport layout
/// for O(headers) row lookups instead of walking all flattened lines.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_thinking_hits(
    chat: &ChatView,
    cache: &ViewportCache,
    text_w: u16,
    scroll_y: usize,
    visible_h: usize,
    x: u16,
    y0: u16,
    out: &mut Vec<ThinkingBtn>,
) {
    let headers = chat.thinking_headers();
    if headers.is_empty() || visible_h == 0 || text_w == 0 || cache.total_rows() == 0 {
        return;
    }
    let viewport_bottom = scroll_y + visible_h;
    for h in headers {
        let header_row = cache.row_of_line(h.header_line_idx);
        if header_row >= viewport_bottom {
            break;
        }
        if header_row >= scroll_y {
            let screen_y = y0.saturating_add((header_row - scroll_y) as u16);
            out.push(ThinkingBtn {
                block_idx: h.block_idx,
                rect: Rect::new(x, screen_y, text_w, 1),
            });
        }
    }
}

/// Populate `out` with one `LiveBtn` per TURN LIVE REGION header line that
/// is currently visible inside the body viewport. Mirrors
/// `record_thinking_hits`; the data source is `ChatView::live_headers`.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_live_hits(
    chat: &ChatView,
    cache: &ViewportCache,
    text_w: u16,
    scroll_y: usize,
    visible_h: usize,
    x: u16,
    y0: u16,
    out: &mut Vec<LiveBtn>,
) {
    let headers = chat.live_headers();
    if headers.is_empty() || visible_h == 0 || text_w == 0 || cache.total_rows() == 0 {
        return;
    }
    let viewport_bottom = scroll_y + visible_h;
    for h in headers {
        let header_row = cache.row_of_line(h.header_line_idx);
        if header_row >= viewport_bottom {
            break;
        }
        if header_row >= scroll_y {
            let screen_y = y0.saturating_add((header_row - scroll_y) as u16);
            out.push(LiveBtn {
                rect: Rect::new(x, screen_y, text_w, 1),
            });
        }
    }
}

/// Populate `out` with one `SubagentGroupBtn` per `> subagents` /
/// `▸ subagents` group header line that is currently visible inside the body
/// viewport. Mirrors `record_live_hits` (header-only target: full text width,
/// one row tall); the data source is `ChatView::subagent_group_headers`.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_subagent_group_hits(
    chat: &ChatView,
    cache: &ViewportCache,
    text_w: u16,
    scroll_y: usize,
    visible_h: usize,
    x: u16,
    y0: u16,
    out: &mut Vec<SubagentGroupBtn>,
) {
    let headers = chat.subagent_group_headers();
    if headers.is_empty() || visible_h == 0 || text_w == 0 || cache.total_rows() == 0 {
        return;
    }
    let viewport_bottom = scroll_y + visible_h;
    for h in headers {
        let header_row = cache.row_of_line(h.header_line_idx);
        if header_row >= viewport_bottom {
            break;
        }
        if header_row >= scroll_y {
            let screen_y = y0.saturating_add((header_row - scroll_y) as u16);
            out.push(SubagentGroupBtn {
                rect: Rect::new(x, screen_y, text_w, 1),
            });
        }
    }
}

/// Populate `out` with one `SubagentBtn` per visible Subagent-block row
/// (expanded state only — `subagent_headers` is empty while collapsed) that
/// is currently visible inside the body viewport. Mirrors
/// `record_thinking_hits`.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_subagent_hits(
    chat: &ChatView,
    cache: &ViewportCache,
    text_w: u16,
    scroll_y: usize,
    visible_h: usize,
    x: u16,
    y0: u16,
    out: &mut Vec<SubagentBtn>,
) {
    let headers = chat.subagent_headers();
    if headers.is_empty() || visible_h == 0 || text_w == 0 || cache.total_rows() == 0 {
        return;
    }
    let viewport_bottom = scroll_y + visible_h;
    for h in headers {
        let header_row = cache.row_of_line(h.header_line_idx);
        if header_row >= viewport_bottom {
            break;
        }
        if header_row >= scroll_y {
            let screen_y = y0.saturating_add((header_row - scroll_y) as u16);
            out.push(SubagentBtn {
                block_idx: h.block_idx,
                rect: Rect::new(x, screen_y, text_w, 1),
            });
        }
    }
}

/// Populate `out` with one `SubagentCancelBtn` per visible RUNNING
/// Subagent-block row (expanded state only — `subagent_headers` is empty
/// while collapsed; finished / cancelled rows are skipped). Mirrors
/// `record_subagent_hits`: same row mapping, but the rect is the
/// right-aligned `SUBAGENT_CANCEL_BTN_W`-cell strip ending at the body's
/// right text edge. Bodies narrower than `SUBAGENT_CANCEL_MIN_TEXT_W`
/// record nothing.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_subagent_cancel_hits(
    chat: &ChatView,
    cache: &ViewportCache,
    text_w: u16,
    scroll_y: usize,
    visible_h: usize,
    x: u16,
    y0: u16,
    out: &mut Vec<SubagentCancelBtn>,
) {
    if text_w < SUBAGENT_CANCEL_MIN_TEXT_W {
        return;
    }
    let headers = chat.subagent_headers();
    if headers.is_empty() || visible_h == 0 || cache.total_rows() == 0 {
        return;
    }
    let viewport_bottom = scroll_y + visible_h;
    let btn_x = x + text_w - SUBAGENT_CANCEL_BTN_W;
    for h in headers {
        let Some(crate::chat::ChatBlock::Subagent {
            id, done: false, ..
        }) = chat.blocks.get(h.block_idx)
        else {
            continue;
        };
        let header_row = cache.row_of_line(h.header_line_idx);
        if header_row >= viewport_bottom {
            break;
        }
        if header_row >= scroll_y {
            let screen_y = y0.saturating_add((header_row - scroll_y) as u16);
            out.push(SubagentCancelBtn {
                call_id: id.clone(),
                rect: Rect::new(btn_x, screen_y, SUBAGENT_CANCEL_BTN_W, 1),
                armed: crate::subagent_cancel::armed_for(chat, id),
            });
        }
    }
}

/// A clickable Compaction-block header. Mirrors `ThinkingBtn`; clicking
/// toggles the block's collapse state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CompactionBtn {
    pub block_idx: usize,
    pub rect: Rect,
}

/// Populate `out` with one `CompactionBtn` per Compaction-block header line
/// that is currently visible inside the body viewport. Mirrors
/// `record_thinking_hits`.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_compaction_hits(
    chat: &ChatView,
    cache: &ViewportCache,
    text_w: u16,
    scroll_y: usize,
    visible_h: usize,
    x: u16,
    y0: u16,
    out: &mut Vec<CompactionBtn>,
) {
    let headers = chat.compaction_headers();
    if headers.is_empty() || visible_h == 0 || text_w == 0 || cache.total_rows() == 0 {
        return;
    }
    let viewport_bottom = scroll_y + visible_h;
    for h in headers {
        let header_row = cache.row_of_line(h.header_line_idx);
        if header_row >= viewport_bottom {
            break;
        }
        if header_row >= scroll_y {
            let screen_y = y0.saturating_add((header_row - scroll_y) as u16);
            out.push(CompactionBtn {
                block_idx: h.block_idx,
                rect: Rect::new(x, screen_y, text_w, 1),
            });
        }
    }
}

/// Populate `out` with one `ToolCallBtn` per clickable ladder row that is
/// currently visible inside the body viewport: turn rows, step rows (while
/// their turn is open), and function-call rows (while their step is open).
#[allow(clippy::too_many_arguments)]
pub(super) fn record_tool_call_hits(
    chat: &ChatView,
    cache: &ViewportCache,
    text_w: u16,
    scroll_y: usize,
    visible_h: usize,
    x: u16,
    y0: u16,
    out: &mut Vec<ToolCallBtn>,
) {
    let headers = chat.tool_call_headers();
    if headers.is_empty() || visible_h == 0 || text_w == 0 || cache.total_rows() == 0 {
        return;
    }
    let viewport_bottom = scroll_y + visible_h;
    for h in headers {
        let header_row = cache.row_of_line(h.header_line_idx);
        if header_row >= viewport_bottom {
            break;
        }
        if header_row >= scroll_y {
            let screen_y = y0.saturating_add((header_row - scroll_y) as u16);
            out.push(ToolCallBtn {
                block_idx: h.block_idx,
                call_idx: h.call_idx,
                rect: Rect::new(x, screen_y, text_w, 1),
            });
        }
    }
}

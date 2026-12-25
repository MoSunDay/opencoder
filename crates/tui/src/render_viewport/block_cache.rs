//! Per-block incremental flatten & wrapped-row cache backing `ViewportCache`.
//!
//! Each rendered slot caches its flattened `Arc<[Line<'static>]>` and per-line
//! wrapped row counts (`Vec<u16>`), plus slot-level prefix-sum arrays
//! (`slot_line_offsets`, `slot_row_offsets`). On tail streaming updates (the
//! hot path in long conversations), only the dirty tail slot is re-flattened
//! and re-wrapped; untouched prefix slots incur zero `Line` clones and zero
//! `Paragraph::line_count` calls.

use std::sync::Arc;

use ratatui::text::Line;

use crate::chat::{ChatView, FlattenStepState};
use crate::chat_dirty::{block_is_animated, block_quick_sig, pending_notices_sig};
use crate::render_viewport::wrapped_rows;

/// Observable counters for incremental viewport refresh verification and benchmarks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IncrementalStats {
    pub full_rebuilds: u64,
    pub incremental_refreshes: u64,
    pub blocks_recomputed: u64,
    pub blocks_reused: u64,
}

#[derive(Clone)]
pub(crate) struct CachedSlot {
    pub(crate) block_idx: usize,
    pub(crate) block_gen: u64,
    pub(crate) quick_sig: u64,
    pub(crate) state_in: FlattenStepState,
    pub(crate) state_out: FlattenStepState,
    pub(crate) lines: Arc<[Line<'static>]>,
    pub(crate) line_rows: Vec<u16>,
}

#[derive(Clone, Default)]
pub(crate) struct BlockCacheState {
    pub(crate) slots: Vec<CachedSlot>,
    /// `slot_line_offsets[s]` = global logical line offset where `slots[s]` begins.
    /// Length is `slots.len() + 1`.
    pub(crate) slot_line_offsets: Vec<usize>,
    /// `slot_row_offsets[s]` = global wrapped screen row offset where `slots[s]` begins.
    /// Length is `slots.len() + 1`.
    pub(crate) slot_row_offsets: Vec<usize>,
    pub(crate) view_id: u64,
    pub(crate) structure_gen: u64,
    pub(crate) last_clock: u64,
    pub(crate) last_blocks_len: usize,
    pub(crate) subagents_collapsed: bool,
    pub(crate) subagents_auto_folded: bool,
    pub(crate) live_collapsed: bool,
    pub(crate) compaction_boundary: Option<usize>,
    pub(crate) tail_sig: u64,
    pub(crate) tail_lines_count: usize,
    pub(crate) last_anim_tick: u32,
    pub(crate) last_now_ms: i64,
    pub(crate) stats: IncrementalStats,
}

impl BlockCacheState {
    pub(crate) fn clear_for_empty(&mut self, chat: &ChatView, anim_tick: u32, now_ms: i64) {
        self.slots.clear();
        self.slot_line_offsets.clear();
        self.slot_line_offsets.push(0);
        self.slot_row_offsets.clear();
        self.slot_row_offsets.push(0);
        self.sync_view_meta(chat, anim_tick, now_ms, 0, 0);
    }

    fn sync_view_meta(
        &mut self,
        chat: &ChatView,
        anim_tick: u32,
        now_ms: i64,
        tail_sig: u64,
        tail_lines_count: usize,
    ) {
        self.view_id = chat.dirty.view_id;
        self.structure_gen = chat.dirty.structure_gen;
        self.last_clock = chat.dirty.clock;
        self.last_blocks_len = chat.blocks.len();
        self.subagents_collapsed = chat.subagents_collapsed;
        self.subagents_auto_folded = chat.subagents_auto_folded;
        self.live_collapsed = chat.live_collapsed;
        self.compaction_boundary = compaction_boundary_for(chat);
        self.tail_sig = tail_sig;
        self.tail_lines_count = tail_lines_count;
        self.last_anim_tick = anim_tick;
        self.last_now_ms = now_ms;
    }

    fn needs_full_rebuild(
        &self,
        chat: &ChatView,
        prev_width: u16,
        width: u16,
        prev_include_live: bool,
        include_live: bool,
    ) -> bool {
        self.slots.is_empty()
            || prev_width != width
            || prev_include_live != include_live
            || self.view_id != chat.dirty.view_id
            || self.structure_gen != chat.dirty.structure_gen
            || self.subagents_collapsed != chat.subagents_collapsed
            || self.subagents_auto_folded != chat.subagents_auto_folded
            || self.compaction_boundary != compaction_boundary_for(chat)
    }

    /// Synchronize per-block cached slots and incrementally update `lines`,
    /// `cum_rows`, and `total_rows`. Returns `true` if any visible line or row
    /// table entry changed (so lazy `CleanModel` must be invalidated).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync(
        &mut self,
        chat: &ChatView,
        prev_width: u16,
        width: u16,
        prev_include_live: bool,
        include_live: bool,
        anim_tick: u32,
        now_ms: i64,
        lines: &mut Vec<Line<'static>>,
        cum_rows: &mut Vec<usize>,
        total_rows: &mut usize,
    ) -> bool {
        let full =
            self.needs_full_rebuild(chat, prev_width, width, prev_include_live, include_live);
        let order = crate::chat::steps_render_order(&chat.blocks);
        let new_tail_sig = if include_live {
            pending_notices_sig(chat)
        } else {
            0
        };
        let time_changed = self.last_anim_tick != anim_tick || self.last_now_ms != now_ms;
        let live_flag_changed = self.live_collapsed != chat.live_collapsed;

        if full {
            self.stats.full_rebuilds += 1;
            self.slots.clear();
            self.slot_line_offsets.clear();
            self.slot_line_offsets.push(0);
            self.slot_row_offsets.clear();
            self.slot_row_offsets.push(0);
            lines.clear();
            cum_rows.clear();
            cum_rows.push(0);

            let mut state = FlattenStepState::default();
            let mut scratch = Vec::new();
            let mut acc_lines = 0usize;
            let mut acc_rows = 0usize;
            for bi in order {
                let slot = compute_slot(
                    chat,
                    bi,
                    &mut state,
                    width,
                    anim_tick,
                    now_ms,
                    include_live,
                    &mut scratch,
                );
                self.stats.blocks_recomputed += 1;
                append_slot_to_flat(&slot, lines, cum_rows, &mut acc_lines, &mut acc_rows);
                self.slot_line_offsets.push(acc_lines);
                self.slot_row_offsets.push(acc_rows);
                self.slots.push(slot);
            }
            let tail_count =
                append_tail_notices(chat, width, include_live, lines, cum_rows, &mut acc_rows);
            *total_rows = acc_rows;
            self.sync_view_meta(chat, anim_tick, now_ms, new_tail_sig, tail_count);
            return true;
        }

        self.stats.incremental_refreshes += 1;
        let old_len = self.slots.len();
        let new_len = order.len();
        let mut first_changed: Option<usize> = None;
        let mut state = FlattenStepState::default();
        let mut scratch = Vec::new();

        // Phase 1: walk `order`, reusing every unchanged CachedSlot in-place
        // and recomputing only dirty/animated/shifted slots.
        let common = old_len.min(new_len);
        for (slot_idx, &bi) in order.iter().enumerate() {
            let block_gen = chat.dirty.block_gen(bi);
            let quick_sig = block_quick_sig(chat, bi);
            let animated = chat.blocks.get(bi).is_some_and(block_is_animated);
            let reusable = slot_idx < common && {
                let cur = &self.slots[slot_idx];
                cur.block_idx == bi
                    && cur.state_in == state
                    && cur.block_gen == block_gen
                    && cur.quick_sig == quick_sig
                    && !(animated && (time_changed || live_flag_changed))
            };
            if reusable {
                state = self.slots[slot_idx].state_out;
                self.stats.blocks_reused += 1;
                continue;
            }
            if first_changed.is_none() {
                first_changed = Some(slot_idx);
            }
            let updated = compute_slot(
                chat,
                bi,
                &mut state,
                width,
                anim_tick,
                now_ms,
                include_live,
                &mut scratch,
            );
            self.stats.blocks_recomputed += 1;
            if slot_idx < self.slots.len() {
                self.slots[slot_idx] = updated;
            } else {
                self.slots.push(updated);
            }
        }
        if new_len < old_len {
            if first_changed.is_none() {
                first_changed = Some(new_len);
            }
            self.slots.truncate(new_len);
        }

        let tail_changed = new_tail_sig != self.tail_sig;
        let Some(start_slot) = first_changed else {
            if !tail_changed {
                self.sync_view_meta(chat, anim_tick, now_ms, new_tail_sig, self.tail_lines_count);
                return false;
            }
            // Only trailing pending notices changed: truncate just the tail!
            let base_lines = *self.slot_line_offsets.last().unwrap_or(&0);
            let mut acc_rows = *self.slot_row_offsets.last().unwrap_or(&0);
            lines.truncate(base_lines);
            cum_rows.truncate(base_lines + 1);
            let tail_count =
                append_tail_notices(chat, width, include_live, lines, cum_rows, &mut acc_rows);
            *total_rows = acc_rows;
            self.sync_view_meta(chat, anim_tick, now_ms, new_tail_sig, tail_count);
            return true;
        };

        // Phase 2: patch prefix-sum offsets, flat `lines`, and `cum_rows`
        // strictly from `start_slot..` onward (O(1) for tail streaming!).
        let base_lines = self.slot_line_offsets[start_slot];
        let mut acc_lines = base_lines;
        let mut acc_rows = self.slot_row_offsets[start_slot];
        self.slot_line_offsets.truncate(start_slot + 1);
        self.slot_row_offsets.truncate(start_slot + 1);
        lines.truncate(base_lines);
        cum_rows.truncate(base_lines + 1);

        for slot in &self.slots[start_slot..] {
            append_slot_to_flat(slot, lines, cum_rows, &mut acc_lines, &mut acc_rows);
            self.slot_line_offsets.push(acc_lines);
            self.slot_row_offsets.push(acc_rows);
        }
        let tail_count =
            append_tail_notices(chat, width, include_live, lines, cum_rows, &mut acc_rows);
        *total_rows = acc_rows;
        self.sync_view_meta(chat, anim_tick, now_ms, new_tail_sig, tail_count);
        true
    }
}

fn compaction_boundary_for(chat: &ChatView) -> Option<usize> {
    if chat.subagents_auto_folded {
        chat.subagent_auto_fold_boundary()
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_slot(
    chat: &ChatView,
    bi: usize,
    state: &mut FlattenStepState,
    width: u16,
    anim_tick: u32,
    now_ms: i64,
    include_live: bool,
    scratch: &mut Vec<Line<'static>>,
) -> CachedSlot {
    let state_in = *state;
    scratch.clear();
    chat.flatten_block_into(bi, state, anim_tick, now_ms, include_live, scratch);
    let state_out = *state;

    let mut line_rows = Vec::with_capacity(scratch.len());
    for line in scratch.iter() {
        let rows = wrapped_rows(line, width);
        line_rows.push(rows.min(u16::MAX as usize) as u16);
    }
    let lines: Arc<[Line<'static>]> = Arc::from(std::mem::take(scratch));
    CachedSlot {
        block_idx: bi,
        block_gen: chat.dirty.block_gen(bi),
        quick_sig: block_quick_sig(chat, bi),
        state_in,
        state_out,
        lines,
        line_rows,
    }
}

fn append_slot_to_flat(
    slot: &CachedSlot,
    lines: &mut Vec<Line<'static>>,
    cum_rows: &mut Vec<usize>,
    acc_lines: &mut usize,
    acc_rows: &mut usize,
) {
    lines.extend(slot.lines.iter().cloned());
    for &r in &slot.line_rows {
        *acc_rows += usize::from(r);
        cum_rows.push(*acc_rows);
    }
    *acc_lines += slot.lines.len();
}

fn append_tail_notices(
    chat: &ChatView,
    width: u16,
    include_live: bool,
    lines: &mut Vec<Line<'static>>,
    cum_rows: &mut Vec<usize>,
    acc_rows: &mut usize,
) -> usize {
    if !include_live {
        return 0;
    }
    let notices = crate::model_session_switch::pending_notice_lines(chat);
    let count = notices.len();
    for line in notices {
        *acc_rows += wrapped_rows(&line, width);
        cum_rows.push(*acc_rows);
        lines.push(line);
    }
    count
}

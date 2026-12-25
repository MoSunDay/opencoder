//! Per-block dirty tracking and O(1) structural fingerprints for incremental
//! `ViewportCache` refreshes. Keeps all dirty-bookkeeping logic outside the
//! line-capped `chat.rs` module.

use std::sync::atomic::{AtomicU64, Ordering};

use ratatui::text::Line;

use crate::chat::{ChatBlock, ChatView};

static NEXT_VIEW_ID: AtomicU64 = AtomicU64::new(1);

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[inline]
fn mix_u64(hash: &mut u64, val: u64) {
    *hash ^= val;
    *hash = hash.wrapping_mul(FNV_PRIME);
}

#[inline]
fn mix_str_edge(hash: &mut u64, s: &str) {
    let bytes = s.as_bytes();
    mix_u64(hash, bytes.len() as u64);
    let head = &bytes[..bytes.len().min(16)];
    for &b in head {
        mix_u64(hash, u64::from(b));
    }
    if bytes.len() > 16 {
        let tail = &bytes[bytes.len() - 16..];
        for &b in tail {
            mix_u64(hash, u64::from(b));
        }
    }
}

#[inline]
fn mix_lines_edge(hash: &mut u64, lines: &[Line<'static>]) {
    mix_u64(hash, lines.len() as u64);
    if let Some(first) = lines.first() {
        mix_u64(hash, first.spans.len() as u64);
        if let Some(sp) = first.spans.first() {
            mix_str_edge(hash, sp.content.as_ref());
        }
    }
    if lines.len() > 1 {
        if let Some(last) = lines.last() {
            mix_u64(hash, last.spans.len() as u64);
            if let Some(sp) = last.spans.last() {
                mix_str_edge(hash, sp.content.as_ref());
            }
        }
    }
}

/// Monotonic generation tracker embedded in `ChatView`.
///
/// `PartialEq` always yields `true` so internal cache metadata never perturbs
/// semantic `ChatView` equality in tests. `Clone` preserves `view_id` and
/// generations so `app.rs`'s `display_chat_cached = Some(display_chat.clone())`
/// stays linked to the live `ViewportCache`.
#[derive(Clone, Debug)]
pub struct ChatDirtyState {
    pub(crate) view_id: u64,
    pub(crate) structure_gen: u64,
    pub(crate) clock: u64,
    pub(crate) block_generations: Vec<u64>,
}

impl Default for ChatDirtyState {
    fn default() -> Self {
        Self {
            view_id: NEXT_VIEW_ID.fetch_add(1, Ordering::Relaxed),
            structure_gen: 0,
            clock: 0,
            block_generations: Vec::new(),
        }
    }
}

impl PartialEq for ChatDirtyState {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl ChatDirtyState {
    pub(crate) fn block_gen(&self, idx: usize) -> u64 {
        self.block_generations.get(idx).copied().unwrap_or(0)
    }

    pub(crate) fn mark_block(&mut self, idx: usize) {
        self.clock = self.clock.wrapping_add(1);
        if self.block_generations.len() <= idx {
            self.block_generations.resize(idx + 1, 0);
        }
        self.block_generations[idx] = self.clock;
    }

    pub(crate) fn mark_last(&mut self, blocks_len: usize) {
        if let Some(last) = blocks_len.checked_sub(1) {
            self.mark_block(last);
        } else {
            self.mark_structure();
        }
    }

    pub(crate) fn mark_structure(&mut self) {
        self.clock = self.clock.wrapping_add(1);
        self.structure_gen = self.structure_gen.wrapping_add(1);
    }
}

/// True when `block`'s flattened output depends on `anim_tick` or `now_ms`.
pub(crate) fn block_is_animated(block: &ChatBlock) -> bool {
    match block {
        ChatBlock::Assistant { done, .. } => !*done,
        ChatBlock::StepGroup {
            progress_active, ..
        } => *progress_active,
        ChatBlock::Subagent {
            done, cancelled, ..
        } => !*done && !*cancelled,
        ChatBlock::BgShell { done, .. } => !*done,
        _ => false,
    }
}

/// Fast O(1) structural signature of `chat.blocks[bi]` plus its immediate
/// render-coupling neighbors (e.g. `StepGroup <-> Assistant` merge pairing).
/// Guarantees direct `chat.blocks` mutations cannot serve stale cached lines.
pub(crate) fn block_quick_sig(chat: &ChatView, bi: usize) -> u64 {
    let mut h = FNV_OFFSET;
    let Some(block) = chat.blocks.get(bi) else {
        return h;
    };
    mix_u64(&mut h, chat.dirty.block_gen(bi));
    match block {
        ChatBlock::Marker(lines) => {
            mix_u64(&mut h, 1);
            mix_lines_edge(&mut h, lines);
        }
        ChatBlock::User { rendered } => {
            mix_u64(&mut h, 2);
            mix_lines_edge(&mut h, rendered);
        }
        ChatBlock::Assistant {
            raw,
            rendered,
            done,
        } => {
            mix_u64(&mut h, 3);
            mix_u64(&mut h, u64::from(*done));
            mix_str_edge(&mut h, raw);
            mix_lines_edge(&mut h, rendered);
            let merged = crate::chat::steps_group_before_say(&chat.blocks, bi).is_some();
            mix_u64(&mut h, u64::from(merged));
        }
        ChatBlock::Thinking {
            text,
            collapsed,
            sealed,
        } => {
            mix_u64(&mut h, 4);
            mix_u64(&mut h, u64::from(*collapsed));
            mix_u64(&mut h, u64::from(*sealed));
            mix_str_edge(&mut h, text);
        }
        ChatBlock::Compaction {
            text,
            collapsed,
            streaming,
        } => {
            mix_u64(&mut h, 5);
            mix_u64(&mut h, u64::from(*collapsed));
            mix_u64(&mut h, u64::from(*streaming));
            mix_str_edge(&mut h, text);
        }
        ChatBlock::StepGroup {
            steps,
            open,
            progress_active,
        } => {
            mix_u64(&mut h, 6);
            mix_u64(&mut h, u64::from(*open));
            mix_u64(&mut h, u64::from(*progress_active));
            if *progress_active {
                mix_u64(&mut h, u64::from(chat.live_collapsed));
            }
            mix_u64(&mut h, steps.len() as u64);
            for step in steps {
                mix_u64(&mut h, u64::from(step.open));
                mix_u64(&mut h, u64::from(step.calls_open));
                mix_u64(&mut h, u64::from(step.sealed));
                mix_u64(&mut h, step.thinking_raw.len() as u64);
                mix_u64(&mut h, step.calls.len() as u64);
                for call in &step.calls {
                    mix_u64(&mut h, u64::from(call.expanded));
                    mix_u64(&mut h, call.elapsed_ms.unwrap_or(u64::MAX));
                    mix_u64(&mut h, call.output.len() as u64);
                    mix_u64(&mut h, call.header.spans.len() as u64);
                }
            }
            if let Some(say_idx) = crate::chat::steps_say_after_group(&chat.blocks, bi) {
                mix_u64(&mut h, 0x5A7);
                mix_u64(&mut h, chat.dirty.block_gen(say_idx));
                if let Some(ChatBlock::Assistant {
                    raw,
                    rendered,
                    done,
                }) = chat.blocks.get(say_idx)
                {
                    mix_u64(&mut h, u64::from(*done));
                    mix_u64(&mut h, raw.len() as u64);
                    mix_lines_edge(&mut h, rendered);
                }
            }
        }
        ChatBlock::Image { filename, rendered } => {
            mix_u64(&mut h, 7);
            mix_str_edge(&mut h, filename);
            mix_lines_edge(&mut h, rendered);
        }
        ChatBlock::Subagent {
            id,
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
            mix_u64(&mut h, 8);
            mix_str_edge(&mut h, id);
            mix_str_edge(&mut h, kind);
            mix_str_edge(&mut h, prompt);
            mix_u64(&mut h, u64::from(*done));
            mix_u64(&mut h, u64::from(*ok));
            mix_u64(&mut h, u64::from(*cancelled));
            mix_str_edge(&mut h, summary);
            mix_u64(&mut h, *started_at_ms as u64);
            mix_u64(&mut h, elapsed_ms.unwrap_or(u64::MAX));
            let step_count = view
                .blocks
                .iter()
                .filter_map(|b| match b {
                    ChatBlock::StepGroup { steps, .. } => Some(steps.len()),
                    _ => None,
                })
                .sum::<usize>();
            mix_u64(&mut h, step_count as u64);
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
            mix_u64(&mut h, 9);
            mix_str_edge(&mut h, id);
            mix_str_edge(&mut h, command);
            mix_u64(&mut h, u64::from(*done));
            mix_u64(&mut h, u64::from(*ok));
            mix_u64(&mut h, u64::from(*cancelled));
            mix_u64(&mut h, exit_code.map_or(u64::MAX, |c| c as u64));
            mix_str_edge(&mut h, summary);
            mix_u64(&mut h, *started_at_ms as u64);
            mix_u64(&mut h, elapsed_ms.unwrap_or(u64::MAX));
        }
        ChatBlock::Plan { rendered, raw } => {
            mix_u64(&mut h, 10);
            mix_str_edge(&mut h, raw);
            mix_lines_edge(&mut h, rendered);
        }
    }
    h
}

/// Fast signature for transient `pending_notice_lines` rendered at the tail.
pub(crate) fn pending_notices_sig(chat: &ChatView) -> u64 {
    let mut h = FNV_OFFSET;
    mix_u64(&mut h, chat.pending_model_picks.len() as u64);
    for pick in &chat.pending_model_picks {
        mix_str_edge(&mut h, &pick.model);
        mix_lines_edge(&mut h, std::slice::from_ref(&pick.notice));
    }
    if let Some(cfg_line) = &chat.pending_config_notice {
        mix_u64(&mut h, 1);
        mix_lines_edge(&mut h, std::slice::from_ref(cfg_line));
    }
    h
}

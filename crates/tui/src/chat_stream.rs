//! One-round streaming reducer for interleaved reasoning and answer deltas.
//!
//! Providers may emit `reasoning -> text -> reasoning -> text` within one
//! LLM round. The transcript contract is `1 Turn = n Steps + Say`: every
//! newly-opened Say CLOSES its turn (`append_text_delta` advances
//! `turn_block_start` below it), so reasoning that resumes after a Say
//! opens the NEXT turn's ladder below the Say instead of joining the group
//! above it — `think -> text -> think -> text` therefore replays as
//! `GROUP / SAY / GROUP / SAY`, each ladder paired with its own closing
//! Say.

use opencoder_llm::estimate;

use super::{ChatBlock, ChatView};

impl ChatView {
    pub(super) fn append_text_delta(&mut self, text: &str) {
        // The progress hint belongs to the pre-Say phase, and the Say
        // BLOCK — even an empty first chunk — ends that phase: the
        // new-block path below pushes the Say and advances the turn floor
        // PAST the running ladder, so this is the LAST walk that can still
        // reach the group. Disarm unconditionally (not just on the first
        // real chunk) or an empty first chunk would strand the group armed
        // forever — the live region would render beside the streaming Say
        // and even past seal. ToolEnd keeps the hint alive for the
        // inter-round gap; the Say landing retires ladder and live region
        // in the same stroke.
        super::steps::set_turn_progress(&mut self.blocks, self.turn_block_start, false);
        let extends_open_say = matches!(
            self.blocks.last(),
            Some(ChatBlock::Assistant { done: false, .. })
        );
        if extends_open_say {
            self.seal_open_thinking();
            if let Some(ChatBlock::Assistant {
                raw, done: false, ..
            }) = self.blocks.last_mut()
            {
                raw.push_str(text);
                self.dirty.mark_last(self.blocks.len());
                return;
            }
        }
        // A NEW Say block closes the current Turn. Any pending Thinking
        // run streamed just before this Say belongs to the turn being
        // closed — fold it into that turn's ladder first (a call-less step
        // when no calls preceded), so thinking never survives outside the
        // ladder. Mirrors the pre-echo flush on user boundaries.
        self.flush_pending_thinking();
        // Closing a Turn is also the ladder's accounting boundary: seal the
        // closing turn's trailing step NOW so its thinking lands in
        // `context_used` exactly once, even before the round ends.
        self.seal_trailing_step();
        // The old open Say can never receive another delta once any block
        // intervened (ladder / tool / marker): seal it NOW — markdown render
        // plus `context_used` accounting — instead of waiting for the
        // round-end repair points. This pins the "at most ONE open Say"
        // invariant: think-after-text interleaving can no longer strand a
        // stack of open Says whose bodies render raw under their merged
        // headers.
        self.finalize_assistant();
        self.blocks.push(ChatBlock::Assistant {
            raw: text.to_string(),
            rendered: Vec::new(),
            done: false,
        });
        // Anchor the run's Say for the reliable-completion repair: the turn
        // floor is about to advance ABOVE this block, so `reconcile` cannot
        // rediscover it by search without risking the previous turn's Say.
        self.round_assistant_idx = Some(self.blocks.len() - 1);
        // A NEW Say block closes the current Turn: the contract is
        // `1 Turn = n Steps + Say`, and one submission may contain SEVERAL
        // such turns (the agent speaks between tool phases). Everything the
        // model does AFTER this Say belongs to the NEXT turn — its
        // thinking/calls must open a fresh ladder BELOW the Say instead of
        // merging into the group above it. Advancing the turn floor past the
        // Say makes every ladder lookup (merge walk, thinking delta, pending
        // flush) start below it, so the old group can never be reached
        // again. The progress hint was already frozen above.
        self.turn_block_start = self.blocks.len();
    }

    pub(super) fn append_reasoning_delta(&mut self, reasoning: &str) {
        // Thinking is a structural part of a step: the delta streams
        // straight into the ladder (see `steps::append_step_thinking_delta`).
        // The admitted turn boundary, not block adjacency, owns the ladder:
        // interleaved Say blocks stay in place while reasoning updates the
        // turn's one StepGroup.
        super::steps::append_step_thinking_delta(
            &mut self.blocks,
            self.turn_block_start,
            reasoning,
        );
    }

    /// Fold any pending Thinking run into the step ladder (see
    /// `steps::flush_pending_thinking`). No-op without pending thinking —
    /// thinking never survives outside the ladder.
    pub(crate) fn flush_pending_thinking(&mut self) {
        super::steps::flush_pending_thinking(&mut self.blocks);
    }

    /// Finalize the current round's trailing Thinking/Assistant group.
    /// Idempotence comes from the per-block `sealed` and `done` flags.
    pub fn finalize_assistant(&mut self) {
        self.seal_open_thinking();
        // The round's Say is the last OPEN Assistant, not necessarily the
        // last block: closing the Say may already have opened the NEXT
        // turn's ladder beneath it.
        // One round may strand SEVERAL open Says: a Say lands, a later
        // ReasoningDelta opens the NEXT turn's ladder beneath it, and the
        // next TextDelta — finding a non-Assistant tail — opens ANOTHER Say
        // (`think -> text -> think -> text` iterates to K open Says). A
        // single `rposition` repair would only seal the last one, leaving
        // the earlier Says `done:false` forever (their bodies render raw
        // markdown under the `Say(n steps)` header). Loop until no open
        // Assistant remains: every stranded Say gets its render and its
        // `context_used` accounting.
        while let Some(idx) = self
            .blocks
            .iter()
            .rposition(|block| matches!(block, ChatBlock::Assistant { done: false, .. }))
        {
            if let Some(ChatBlock::Assistant {
                raw,
                rendered,
                done,
            }) = self.blocks.get_mut(idx)
            {
                if !*done {
                    self.context_used += estimate(raw) as u64;
                    *rendered = crate::markdown::render(raw);
                    *done = true;
                }
            }
        }
        // Round end for the ladder: account the streamed step thinking once
        // (per-step `sealed` flag). Disclosure state is user-owned: sealing
        // must not close a turn or step the user opened while it streamed.
        self.seal_trailing_step();
    }

    /// Seal the trailing step's streamed thinking into `context_used`
    /// (idempotent via `Step::sealed`) without changing any disclosure state.
    /// An interleaved round's finalized Say rides on top of its group, so the
    /// walk skips trailing sealed Assistants.
    fn seal_trailing_step(&mut self) {
        // A Say closes its Turn and advances the turn floor below itself,
        // so the first-from-floor search can no longer see the closing
        // turn's ladder. The ladder that may still hold an UNSEALED
        // trailing step is always the LAST group in the flow: every
        // earlier turn's steps were sealed at their own closing boundary.
        let Some(idx) = self
            .blocks
            .iter()
            .rposition(|block| matches!(block, ChatBlock::StepGroup { .. }))
        else {
            return;
        };
        let ChatBlock::StepGroup { steps, .. } = &mut self.blocks[idx] else {
            unreachable!("step-group index was matched above");
        };
        // Only an UNSEALED trailing step belongs to the round being
        // finalized. Sealed groups are past rounds' and must not be touched.
        if let Some(step) = steps.last_mut() {
            if !step.sealed {
                self.context_used += estimate(&step.thinking_raw) as u64;
                // Finalization is the one eager render for a hidden step;
                // streaming deltas themselves remain O(1) source appends.
                super::steps::render_step_thinking(step);
                step.sealed = true;
            }
        }
    }

    /// Replace the current turn's streamed parent answer with the reliable
    /// completed text held by `SessionState`. This is the lossless boundary
    /// for parent `TextDelta` chunks intentionally shed under UI backpressure.
    pub fn reconcile_completed_assistant(&mut self, completed: &str) {
        let completed = crate::terminal_text::sanitize_multiline(completed).into_owned();
        if completed.is_empty() {
            return;
        }

        super::steps::set_turn_progress(&mut self.blocks, self.turn_block_start, false);

        let floor = self.turn_block_start.min(self.blocks.len());
        // The block to repair is the Say THIS run opened (`round_assistant_idx`),
        // NOT "the last Assistant in the flow": when every `TextDelta` of the
        // run was shed under backpressure the last Assistant belongs to the
        // PREVIOUS turn, and overwriting it would collapse two prompts into
        // one answer. The anchor is kept (not consumed): a duplicate
        // AssistantFinal re-repairs the same block idempotently instead of
        // inserting a second Say. Turn admission (`begin_turn` /
        // `reanchor_turn_after_user_echo`) and whole-view rebuilds clear it.
        let assistant_idx = self
            .round_assistant_idx
            .filter(|idx| matches!(self.blocks.get(*idx), Some(ChatBlock::Assistant { .. })));

        if let Some(idx) = assistant_idx.filter(|idx| *idx > floor) {
            self.seal_thinking_range(floor, idx);
        }
        if let Some(idx) = assistant_idx {
            if let ChatBlock::Assistant {
                raw,
                rendered,
                done,
            } = &mut self.blocks[idx]
            {
                if *done {
                    self.context_used = self.context_used.saturating_sub(estimate(raw) as u64);
                }
                *raw = completed;
                *rendered = crate::markdown::render(raw);
                *done = true;
                self.context_used += estimate(raw) as u64;
            }
            return;
        }

        // `Done` may already have appended its empty separator. Insert the
        // recovered Say block before trailing empty markers so block order
        // remains Thinking -> Say -> separator even when every text delta was
        // shed before reaching the UI.
        let insert_at = self.blocks[floor..]
            .iter()
            .rposition(|block| !is_empty_marker(block))
            .map_or(floor, |relative| floor + relative + 1);
        let rendered = crate::markdown::render(&completed);
        self.context_used += estimate(&completed) as u64;
        self.blocks.insert(
            insert_at,
            ChatBlock::Assistant {
                raw: completed,
                rendered,
                done: true,
            },
        );
    }

    /// True when the current round's unsealed step reasoning is hidden by a
    /// collapsed turn or step. Used to coalesce invisible delta-only batches.
    pub fn last_open_thinking_collapsed(&self) -> bool {
        let floor = self.turn_block_start.min(self.blocks.len());
        let step_hidden = self.blocks[floor..].iter().find_map(|block| match block {
            ChatBlock::StepGroup {
                steps,
                open,
                progress_active,
                ..
            } => steps.last().filter(|step| !step.sealed).map(|step| {
                // The turn live area shows the current step's thinking
                // below the folded ladder, so a running turn is never hidden.
                !((*open && step.open) || *progress_active)
            }),
            _ => None,
        });
        step_hidden == Some(true)
            || self.open_thinking_index().is_some_and(|idx| {
                matches!(
                    self.blocks.get(idx),
                    Some(ChatBlock::Thinking {
                        collapsed: true,
                        sealed: false,
                        ..
                    })
                )
            })
    }

    fn seal_open_thinking(&mut self) {
        let Some(idx) = self.open_thinking_index() else {
            return;
        };
        if let ChatBlock::Thinking { text, sealed, .. } = &mut self.blocks[idx] {
            if !*sealed {
                self.context_used += estimate(text) as u64;
                *sealed = true;
            }
        }
    }

    fn seal_thinking_range(&mut self, start: usize, end: usize) {
        for block in &mut self.blocks[start..end] {
            if let ChatBlock::Thinking { text, sealed, .. } = block {
                if !*sealed {
                    self.context_used += estimate(text) as u64;
                    *sealed = true;
                }
            }
        }
    }

    fn open_thinking_index(&self) -> Option<usize> {
        let last_idx = self.blocks.len().checked_sub(1)?;
        match self.blocks.get(last_idx) {
            Some(ChatBlock::Thinking { sealed: false, .. }) => Some(last_idx),
            Some(ChatBlock::Assistant { done: false, .. }) => {
                let thinking_idx = last_idx.checked_sub(1)?;
                matches!(
                    self.blocks.get(thinking_idx),
                    Some(ChatBlock::Thinking { sealed: false, .. })
                )
                .then_some(thinking_idx)
            }
            _ => None,
        }
    }
}

fn is_empty_marker(block: &ChatBlock) -> bool {
    matches!(
        block,
        ChatBlock::Marker(lines)
            if lines.iter().all(|line| line.spans.iter().all(|span| span.content.is_empty()))
    )
}

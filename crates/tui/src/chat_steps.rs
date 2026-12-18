//! Shared step semantics for `ChatBlock::StepGroup` — one implementation used
//! by BOTH the live streaming path (`ChatView::apply`) and replay
//! (`session_ui::replay`), so step boundaries never drift between them.
//!
//! A step is one reasoning run plus every function call that follows it.
//! Function-call completion and provider-round boundaries do not split a
//! step: calls keep accumulating until the next reasoning run begins.
//!
//! A user turn owns one `StepGroup` per Say-closed sub-turn: live updates
//! use the explicit `turn_block_start` boundary (advanced below every
//! newly-opened Say), while replay canonicalizes message pairs at real
//! `User` blocks and the `Assistant` Says that cap each sub-turn. Every
//! user input (submit, consumed steer, consumed queued prompt) re-anchors
//! the floor below its echo, so each turn renders its own `N Steps + Say`
//! pair and never merges into a previous turn's ladder.
//!
//! Thinking absorption: every round's reasoning lives strictly step-local —
//! pending `Thinking` blocks trailing the flow (even behind the turn's own
//! `Assistant` speech) fold into the step the next `ToolStart` opens, and a
//! round no tool call follows flushes into a call-less step at run-end /
//! boundary pushes (`flush_pending_thinking`). Thinking never survives as a
//! top-level block at rest; replay applies the same fold via
//! `steps_replay::coalesce_steps` (`chat_steps_replay.rs`).
//!
//! Disclosure is ALWAYS user-controlled: every ladder is folded by default
//! and no streaming event opens or closes a level. While a turn runs
//! (`progress_active`) the renderer draws the CURRENT (last) step as a
//! render-only TURN LIVE AREA directly below the running ladder, inside
//! the transcript window and above any subagent blocks (see
//! `chat_live_turn.rs`); the ladder itself hides the in-flight step until
//! it settles, and the area retires when progress settles. This module
//! only keeps the live area's thinking materialized while it is visible.

use ratatui::text::Line;

use super::{ChatBlock, Step, ToolCall};

/// One clickable row inside a `StepGroup`'s three-level ladder: the turn row
/// (toggles all steps), a step row (toggles that step), a calls aggregation
/// row (toggles that step's call list), or a function-call row (toggles that
/// call's result).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StepTarget {
    Group,
    Step(usize),
    Calls(usize),
    Call(usize, usize),
}

/// The group's currently rendered click targets, in visual order: the group
/// row always; while the turn is open each step row; while a step is open,
/// its calls aggregation row; while that list is open, each function-call
/// row. Mirrors the `collect_headers` walk exactly, so
/// `ToolCallHeader::call_idx` indexes this list and `toggle_tool_call_at`
/// resolves the same row the renderer drew.
pub(crate) fn visible_targets(open: bool, steps: &[Step]) -> Vec<StepTarget> {
    let mut out = vec![StepTarget::Group];
    if !open {
        return out;
    }
    for (si, step) in steps.iter().enumerate() {
        out.push(StepTarget::Step(si));
        if !step.open || step.calls.is_empty() {
            continue;
        }
        out.push(StepTarget::Calls(si));
        if step.calls_open {
            for ci in 0..step.calls.len() {
                out.push(StepTarget::Call(si, ci));
            }
        }
    }
    out
}

/// The steps the LADDER renders. While the group runs (`progress_active`,
/// i.e. no Say has begun) the LAST step is IN FLIGHT — it streams only in
/// the TURN LIVE REGION below the ladder and enters the ladder (history)
/// only once it settles (Say begins / turn ends). Render
/// (`chat_step_render.rs`), hit accounting (`chat_headers.rs`) and click
/// toggles (`ChatView::toggle_tool_call_at`) all slice through here — one
/// gating, no drift.
pub(crate) fn settled_steps(progress_active: bool, steps: &[Step]) -> &[Step] {
    if progress_active {
        &steps[..steps.len().saturating_sub(1)]
    } else {
        steps
    }
}

/// Pairing across `Subagent` blocks — the ONE lookup shared by render
/// (`chat_flatten.rs`) and hit accounting (`chat_headers.rs`), so neither
/// side can disagree about which Say closes which ladder.
///
/// A `task` call never enters the ladder (its reasoning folds into a
/// call-less step), but the `Subagent` block it opens IS pushed between the
/// turn's ladder and the Say that closes it: `[StepGroup, Subagent,
/// Assistant]` — live (`SubagentStart` pushes the block while
/// `turn_block_start` stays on the ladder) and replay (child blocks
/// interleave under their parent message; `normalize_turn_groups` caps the
/// segment at the Say) alike. Those blocks are TRANSPARENT to the pair — the
/// Say still belongs to the ladder above them — so both walks skip
/// `Subagent` blocks and stop at the first anything-else. Every other
/// intervening block (a User echo, an older Say, a newer ladder, a marker, a
/// Compaction) still breaks the pair exactly as before.
///
/// - [`say_after_group`] — the ladder's follower Say (streaming OR sealed;
///   the caller tells them apart by `done`), walking FORWARD;
/// - [`group_before_say`] — the Say's ladder, walking BACKWARD.
pub(crate) fn say_after_group(blocks: &[ChatBlock], group: usize) -> Option<usize> {
    for (i, block) in blocks.iter().enumerate().skip(group + 1) {
        match block {
            ChatBlock::Subagent { .. } | ChatBlock::BgShell { .. } => continue,
            ChatBlock::Assistant { .. } => return Some(i),
            _ => return None,
        }
    }
    None
}

/// The reverse walk of [`say_after_group`]: the ladder whose Say `say` is.
pub(crate) fn group_before_say(blocks: &[ChatBlock], say: usize) -> Option<usize> {
    let head = &blocks[..say.min(blocks.len())];
    for (i, block) in head.iter().enumerate().rev() {
        match block {
            ChatBlock::Subagent { .. } | ChatBlock::BgShell { .. } => continue,
            ChatBlock::StepGroup { .. } => return Some(i),
            _ => return None,
        }
    }
    None
}

/// Render order shared by `flatten_with` and `collect_headers`: block order,
/// except that the `Subagent` blocks a ladder's Say-pair skips over
/// (`say_after_group`) render BEFORE that ladder. The pair — merged header,
/// ladder, Say body — stays ONE contiguous unit, so the subagent section
/// sits ABOVE the Say instead of cutting through it, exactly where it
/// already sits while the Say streams (the ladder is retired then).
/// Streaming and sealed followers alike, so the order does not jump when
/// the Say seals. `say_after_group` stops at the first non-Subagent block,
/// so `group + 1..say` is precisely the run to hoist.
pub(crate) fn render_order(blocks: &[ChatBlock]) -> Vec<usize> {
    let mut order = Vec::with_capacity(blocks.len());
    let mut i = 0;
    while i < blocks.len() {
        if matches!(blocks[i], ChatBlock::StepGroup { .. }) {
            if let Some(say) = say_after_group(blocks, i) {
                order.extend(i + 1..say);
                order.push(i);
                i = say;
                continue;
            }
        }
        order.push(i);
        i += 1;
    }
    order
}

/// True when block `bi`'s FIRST rendered line is a Say header: a standalone
/// Say (`say:` row, streaming or unpaired) or a ladder whose follower Say
/// merges into its own header row (`Say(n steps)`; a streaming follower
/// retires the ladder, leaving the same Say row next). Drives the blank
/// line between a subagent section and the Say below it.
pub(crate) fn opens_with_say(blocks: &[ChatBlock], bi: usize) -> bool {
    match blocks.get(bi) {
        Some(ChatBlock::Assistant { .. }) => group_before_say(blocks, bi).is_none(),
        Some(ChatBlock::StepGroup { .. }) => say_after_group(blocks, bi).is_some(),
        _ => false,
    }
}

/// A reasoning delta starts a new step after the previous step has already
/// reached calls (or was explicitly sealed). Further deltas of the same
/// reasoning run append to the still-open, call-less step.
fn reasoning_starts_step(steps: &[Step]) -> bool {
    match steps.last() {
        Some(s) => !s.calls.is_empty() || s.sealed,
        None => true,
    }
}

/// Append `call` to the current reasoning-owned step. Calls never create a
/// boundary themselves: sequential and parallel calls both accumulate until
/// a later reasoning run opens the next step. `thinking` is a compatibility
/// input for callers folding an old top-level Thinking block.
fn append_step_call(steps: &mut Vec<Step>, mut thinking: Vec<Line<'static>>, call: ToolCall) {
    let thinking_raw = span_text(&thinking);
    if steps.is_empty() || (!thinking.is_empty() && reasoning_starts_step(steps)) {
        steps.push(Step {
            thinking_raw,
            thinking,
            thinking_dirty: false,
            calls: vec![call],
            open: false,
            calls_open: false,
            sealed: true,
        });
        return;
    }
    if let Some(s) = steps.last_mut() {
        if !thinking.is_empty() {
            s.thinking_raw.push_str(&thinking_raw);
            if !s.thinking_dirty {
                s.thinking.append(&mut thinking);
            }
        }
        s.calls.push(call);
    }
}

/// A fresh single-step group carrying `call` (live `ToolStart` with no
/// trailing group, replayed group seeds, orphan synthesis). Starts folded
/// (every level collapsed); live callers arm it via `set_turn_progress`,
/// which only drives the spinner + the turn live area, never disclosure.
pub(crate) fn single_step_group(call: ToolCall, thinking: Vec<Line<'static>>) -> ChatBlock {
    let thinking_raw = span_text(&thinking);
    ChatBlock::StepGroup {
        steps: vec![Step {
            thinking_raw,
            thinking,
            thinking_dirty: false,
            calls: vec![call],
            open: false,
            calls_open: false,
            sealed: true,
        }],
        open: false,
        progress_active: false,
    }
}

/// Set the progress animation on the canonical StepGroup owned by the
/// current admitted user turn. Presentation blocks inside the turn are
/// ignored; the first group after `turn_start` is the single source of truth.
pub(crate) fn set_turn_progress(blocks: &mut [ChatBlock], turn_start: usize, active: bool) -> bool {
    let floor = turn_start.min(blocks.len());
    // Say is the terminal presentation of a Step. Once non-empty assistant
    // output exists in this admitted turn, later reasoning/tool frames must
    // not re-arm the progress indicator on the already-finished ladder.
    let active = active && !turn_has_say(&blocks[floor..]);
    let Some(group) = blocks[floor..]
        .iter_mut()
        .find(|block| matches!(block, ChatBlock::StepGroup { .. }))
    else {
        return false;
    };
    let ChatBlock::StepGroup {
        progress_active, ..
    } = group
    else {
        unreachable!("step-group was matched above");
    };
    *progress_active = active;
    true
}

fn turn_has_say(blocks: &[ChatBlock]) -> bool {
    blocks
        .iter()
        .any(|block| matches!(block, ChatBlock::Assistant { raw, .. } if !raw.is_empty()))
}

/// Concatenate already-rendered spans as a plain-text fallback for replayed
/// or one-shot step construction. Live streaming never round-trips through
/// this lossy representation; it accumulates `Step::thinking_raw` instead.
pub(crate) fn span_text(lines: &[Line<'static>]) -> String {
    let mut out = String::new();
    for line in lines {
        for span in &line.spans {
            out.push_str(&span.content);
        }
    }
    out
}

/// The insert floor for a NEW ladder: when a turn-boundary blank Marker sits
/// exactly at `floor`, insert BELOW it — the new turn's ladder must not slip
/// between the previous Say's body and its boundary blank (that stranded the
/// stale marker mid-turn and stacked a second blank under the pair).
/// Non-blank markers (errors, system lines) keep the ladder below them.
fn insert_floor(blocks: &[ChatBlock], floor: usize) -> usize {
    let blank_marker = |b: &ChatBlock| {
        matches!(b, ChatBlock::Marker(lines)
            if lines.iter().all(|l| l.spans.iter().all(|s| s.content.trim().is_empty())))
    };
    match blocks.get(floor) {
        Some(b) if blank_marker(b) => floor + 1,
        _ => floor,
    }
}

/// Stream one reasoning delta straight into the ladder — thinking is a
/// structural part of a step, never a top-level block. The first delta after
/// one or more calls opens a new step; later deltas append there, and every
/// call before the next reasoning run remains in the preceding step. A fresh
/// group is pushed when the turn has no ladder yet. Disclosure never moves:
/// the ladder is always folded unless the user opened it. What DOES render
/// while `should_show_progress` (the live-preview gate: no Say yet in this
/// turn) is the materialized markdown of the CURRENT step, because the
/// preview renders the last step expanded below the folded `N Steps` row.
///
/// An open streaming `Assistant` (the round's Say) rides on top of the
/// ladder: the caller pops it before calling and pushes it back after, so
/// the delta always addresses the group underneath.
pub(crate) fn append_step_thinking_delta(
    blocks: &mut Vec<ChatBlock>,
    turn_start: usize,
    delta: &str,
) -> Option<usize> {
    if delta.is_empty() {
        return None;
    }
    let floor = turn_start.min(blocks.len());
    let should_show_progress = !turn_has_say(&blocks[floor..]);
    let found = blocks[floor..]
        .iter()
        .position(|block| matches!(block, ChatBlock::StepGroup { .. }))
        .map(|relative| floor + relative);
    let (group_idx, inserted_at) = match found {
        Some(idx) => (idx, None),
        None => {
            let at = insert_floor(blocks, floor);
            blocks.insert(
                at,
                ChatBlock::StepGroup {
                    steps: Vec::new(),
                    open: false,
                    progress_active: should_show_progress,
                },
            );
            (at, Some(at))
        }
    };
    if let ChatBlock::StepGroup {
        steps,
        open,
        progress_active,
        ..
    } = &mut blocks[group_idx]
    {
        *progress_active = should_show_progress;
        if reasoning_starts_step(steps) {
            steps.push(Step {
                thinking_raw: delta.to_string(),
                thinking: Vec::new(),
                thinking_dirty: true,
                calls: Vec::new(),
                open: false,
                calls_open: false,
                sealed: false,
            });
            // A fresh step takes over the turn live area while the turn runs:
            // materialize its first delta so the preview renders markdown
            // right away (the finished steps above stay folded inside the
            // ladder — no auto-open/auto-fold anywhere).
            if should_show_progress {
                if let Some(step) = steps.last_mut() {
                    render_step_thinking(step);
                }
            }
        } else if let Some(step) = steps.last_mut() {
            step.thinking_raw.push_str(delta);
            // Mark dirty BEFORE the visibility-gated render: the expand-time
            // render (`toggle_tool_call_at`) already cleared the flag, so a
            // visible step would otherwise freeze on its first delta after
            // being expanded — new thinking output stops appearing.
            step.thinking_dirty = true;
            // Visible when the user opened this step OR when the folded
            // ladder is folded; the turn live area shows the running step.
            if (*open && step.open) || should_show_progress {
                render_step_thinking(step);
            }
        }
    }
    inserted_at
}

/// Add a call to the one canonical ladder owned by the current user turn.
/// `turn_start` is the live boundary set by `ChatView::begin_turn`; Say,
/// image, marker, and subagent blocks inside that turn never manufacture a
/// second top-level group. A newly-created group is inserted at the boundary
/// so the settled order is always `N Steps` followed by the turn's Say.
pub(crate) fn merge_turn_call(
    blocks: &mut Vec<ChatBlock>,
    turn_start: usize,
    thinking: Vec<Line<'static>>,
    call: ToolCall,
) -> Option<usize> {
    let floor = turn_start.min(blocks.len());
    if let Some(idx) = blocks[floor..]
        .iter()
        .position(|block| matches!(block, ChatBlock::StepGroup { .. }))
        .map(|relative| floor + relative)
    {
        if let ChatBlock::StepGroup { steps, .. } = &mut blocks[idx] {
            append_step_call(steps, thinking, call);
        }
        return None;
    }
    let at = insert_floor(blocks, floor);
    blocks.insert(at, single_step_group(call, thinking));
    Some(at)
}

/// Materialize accumulated reasoning only when a step is visible.
pub(crate) fn render_step_thinking(step: &mut Step) {
    if step.thinking_dirty {
        step.thinking = crate::markdown::render(&step.thinking_raw);
        step.thinking_dirty = false;
    }
}

/// A fresh single-step group holding only `thinking` (no function calls) —
/// the ladder shape for a pure-text round at flush time. Starts settled
/// (group + step collapsed), mirroring `single_step_group`.
pub(crate) fn thinking_step_group(thinking: Vec<Line<'static>>) -> ChatBlock {
    let thinking_raw = span_text(&thinking);
    ChatBlock::StepGroup {
        steps: vec![Step {
            thinking_raw,
            thinking,
            thinking_dirty: false,
            calls: Vec::new(),
            open: false,
            calls_open: false,
            sealed: true,
        }],
        open: false,
        progress_active: false,
    }
}

/// Place already-rendered `thinking` into the step ladder at a point where no
/// tool call will consume it (run end, or a boundary push). Walking backwards
/// over the trailing run of `Assistant` blocks — the turn's own speech, still
/// transparent exactly like the absorb walk — a trailing `StepGroup` of this
/// turn gains the thinking as a call-less step; any other block (User echo,
/// Marker, Subagent, ...) caps the run, and a fresh single-step group is
/// inserted before the speech (or the boundary itself when no speech
/// trails). Returns the insert position when a NEW group was inserted, so
/// callers that track block positions can account for the shift.
/// Pure w.r.t. everything but `blocks`.
pub(crate) fn place_thinking_step(
    blocks: &mut Vec<ChatBlock>,
    thinking: Vec<Line<'static>>,
) -> Option<usize> {
    if thinking.is_empty() {
        return None;
    }
    let mut insert_at = blocks.len();
    for i in (0..blocks.len()).rev() {
        match &mut blocks[i] {
            ChatBlock::Assistant { .. } => insert_at = i,
            ChatBlock::StepGroup { steps, .. } => {
                steps.push(Step {
                    thinking_raw: span_text(&thinking),
                    thinking,
                    thinking_dirty: false,
                    calls: Vec::new(),
                    open: false,
                    calls_open: false,
                    sealed: true,
                });
                return None;
            }
            _ => {
                // The thinking streamed after this boundary (it was the
                // absorb walk's stop block) — the ladder belongs to the
                // current segment, i.e. right AFTER the boundary block.
                insert_at = i + 1;
                break;
            }
        }
    }
    blocks.insert(insert_at, thinking_step_group(thinking));
    Some(insert_at)
}

/// Flush the pending `Thinking` run into the ladder: `absorb_pending_thinking`
/// collects + removes the trailing blocks (Assistant-transparent, boundary-
/// capped), then [`place_thinking_step`] files them as a call-less step.
/// Called at every push where no `ToolStart` can follow — run end (Done /
/// Error), user-echo, subagent, marker, compaction, `!cmd` — so the invariant
/// "thinking exists only at the tail or inside the ladder" holds after every
/// event.
pub(crate) fn flush_pending_thinking(blocks: &mut Vec<ChatBlock>) -> Option<usize> {
    let thinking = absorb_pending_thinking(blocks);
    place_thinking_step(blocks, thinking)
}

/// Absorb the round's pending `Thinking` blocks from the tail of `blocks`,
/// returning their rendered markdown in transcript order and removing the
/// blocks. Walking backwards, `Assistant` blocks are transparent — they are
/// the turn's own speech (intermediate remarks or the final Say), never a
/// round boundary — so reasoning streamed before interim text still folds
/// into the step the next `ToolStart` opens. Any other block type (User,
/// Marker, StepGroup, Subagent, Compaction, Image, Plan) is a boundary: the
/// walk stops there, so a previous user segment's thinking is never
/// absorbed. Pure w.r.t. everything but the argument.
pub(crate) fn absorb_pending_thinking(blocks: &mut Vec<ChatBlock>) -> Vec<Line<'static>> {
    // `drop_idx` is collected in descending index order (backwards walk).
    let mut texts: Vec<String> = Vec::new();
    let mut drop_idx: Vec<usize> = Vec::new();
    for (i, block) in blocks.iter().enumerate().rev() {
        match block {
            ChatBlock::Assistant { .. } => continue,
            // A sealed run is already counted and rendered where it sits —
            // only an UNSEALED run is "pending" and may fold into a ladder.
            ChatBlock::Thinking {
                text,
                sealed: false,
                ..
            } => {
                texts.push(text.clone());
                drop_idx.push(i);
            }
            ChatBlock::Thinking { sealed: true, .. } => break,
            _ => break,
        }
    }
    if drop_idx.is_empty() {
        return Vec::new();
    }
    // The backwards walk collected descending indices; the rebuild below
    // walks ascending, so reverse into ascending order first.
    drop_idx.reverse();
    let mut drop_iter = drop_idx.into_iter().peekable();
    let mut kept: Vec<ChatBlock> = Vec::with_capacity(blocks.len() - drop_iter.len());
    for (i, block) in blocks.drain(..).enumerate() {
        if drop_iter.peek() == Some(&i) {
            drop_iter.next();
        } else {
            kept.push(block);
        }
    }
    *blocks = kept;
    // Undo the backwards walk, then render each block's markdown in order.
    let mut thinking = Vec::new();
    for text in texts.into_iter().rev() {
        let mut rendered = crate::markdown::render(&text);
        thinking.append(&mut rendered);
    }
    thinking
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_targets_mirror_the_three_level_ladder() {
        let step = |open: bool, calls_open: bool, calls: usize| Step {
            thinking_raw: String::new(),
            thinking: Vec::new(),
            thinking_dirty: false,
            calls: (0..calls)
                .map(|i| ToolCall {
                    id: format!("c{i}"),
                    header: Line::from("h"),
                    output: Vec::new(),
                    started_at_ms: None,
                    elapsed_ms: None,
                    expanded: false,
                })
                .collect(),
            open,
            calls_open,
            sealed: true,
        };
        let steps = vec![
            step(false, false, 2),
            step(true, false, 1),
            step(true, true, 1),
        ];
        // Group closed: only the group row.
        assert_eq!(visible_targets(false, &steps), vec![StepTarget::Group]);
        // Turn open: every step row is present; open steps add the calls
        // aggregation row, and only a calls-open step adds its call rows.
        assert_eq!(
            visible_targets(true, &steps),
            vec![
                StepTarget::Group,
                StepTarget::Step(0),
                StepTarget::Step(1),
                StepTarget::Calls(1),
                StepTarget::Step(2),
                StepTarget::Calls(2),
                StepTarget::Call(2, 0),
            ]
        );
    }

    #[test]
    fn absorb_pending_thinking_walks_back_over_assistant_blocks() {
        let mk = |blocks: Vec<ChatBlock>| blocks;
        // Both runs UNSEALED: only an unsealed run is "pending" and may
        // fold; the Assistant speech in between is transparent.
        let mut blocks = mk(vec![
            ChatBlock::User {
                rendered: Vec::new(),
            },
            ChatBlock::Thinking {
                text: "first".into(),
                collapsed: true,
                sealed: false,
            },
            ChatBlock::Assistant {
                raw: String::new(),
                rendered: Vec::new(),
                done: true,
            },
            ChatBlock::Thinking {
                text: "second".into(),
                collapsed: true,
                sealed: false,
            },
            ChatBlock::Assistant {
                raw: "say".into(),
                rendered: Vec::new(),
                done: true,
            },
        ]);
        let thinking = absorb_pending_thinking(&mut blocks);
        let joined: String = thinking
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(
            joined.contains("first") && joined.contains("second"),
            "both thinking blocks absorbed in order: {joined:?}"
        );
        // The Assistant blocks survive; the Thinking blocks are gone.
        assert_eq!(blocks.len(), 3);
        assert!(matches!(blocks[1], ChatBlock::Assistant { .. }));
        assert!(!blocks
            .iter()
            .any(|b| matches!(b, ChatBlock::Thinking { .. })));

        // A sealed run is already counted + rendered where it sits: the
        // backwards walk STOPS at it, so an older sealed run never folds a
        // second time.
        let mut sealed_case = mk(vec![
            ChatBlock::Thinking {
                text: "old".into(),
                collapsed: true,
                sealed: true,
            },
            ChatBlock::Assistant {
                raw: "mid".into(),
                rendered: Vec::new(),
                done: true,
            },
            ChatBlock::Thinking {
                text: "new".into(),
                collapsed: true,
                sealed: false,
            },
            ChatBlock::Assistant {
                raw: "say".into(),
                rendered: Vec::new(),
                done: true,
            },
        ]);
        let absorbed = absorb_pending_thinking(&mut sealed_case);
        let joined: String = absorbed
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(
            joined.contains("new"),
            "only the pending run folds: {joined:?}"
        );
        assert!(!joined.contains("old"), "sealed runs stay put: {joined:?}");
        assert_eq!(sealed_case.len(), 3, "only the unsealed block is removed");
    }

    #[test]
    fn absorb_pending_thinking_stops_at_the_user_boundary() {
        // A User block is an opaque boundary: thinking from a PREVIOUS turn
        // (before the prompt) must never leak into the next turn's step.
        let mut blocks = vec![
            ChatBlock::Thinking {
                text: "previous turn".into(),
                collapsed: true,
                sealed: true,
            },
            ChatBlock::User {
                rendered: Vec::new(),
            },
            ChatBlock::Assistant {
                raw: "say".into(),
                rendered: Vec::new(),
                done: true,
            },
        ];
        assert!(absorb_pending_thinking(&mut blocks).is_empty());
        assert_eq!(blocks.len(), 3, "nothing behind a User block is touched");
    }
}

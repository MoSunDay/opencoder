use std::collections::VecDeque;

use ratatui::text::{Line, Span};

use crate::model_session_switch::PendingModelPick;

/// Braille spinner frames shown next to a running subagent header. Matches the
/// status-bar spinner in `render.rs` so the UI has one consistent motion.
/// `pub(crate)`: copy-mode's cleaner strips the running call header's frame
/// by matching these exact glyphs.
pub(crate) const SPINNER: [&str; 10] = [
    "\u{280b}", "\u{2819}", "\u{2839}", "\u{2838}", "\u{283c}", "\u{2834}", "\u{2826}", "\u{2827}",
    "\u{2807}", "\u{280f}",
];

/// Maximum number of lines captured from a single tool-result event. Even
/// when the user expands a tool-output block, memory and per-refresh
/// `flatten_with` cost are bounded. Collapsed mode still renders only the
/// header.
pub(crate) const TOOL_OUTPUT_LINES: usize = 200;

/// Display-column budget of a subagent card's summary row
/// (`ChatBlock::Subagent::summary`), shared by the live path
/// (`mark_subagent_done`) and every replay path (`session_ui`'s card builder,
/// `build_subagent_block`) so both render the same single bounded row. The live
/// `SubagentEnd.summary` is a short preview built by the session; a persisted
/// task `result` is the full text (multi-line, possibly kilobytes). Aligned
/// with the session's preview length and the web client's summary cap.
pub(crate) const SUBAGENT_SUMMARY_COLS: usize = 120;

/// A single visual block in the transcript. Replaces the flat `Vec<Line>`
/// model so we can have collapsible thinking blocks, streaming-vs-rendered
/// assistant text, and tool blocks with structured output.
/// UI transcript model held in `Vec<ChatBlock>` (heap-allocated). The
/// `Subagent` variant deliberately nests a `ChatView` (which itself holds
/// `Vec<ChatBlock>`) to fold subagent transcripts; this recursion makes one
/// variant large by design.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum ChatBlock {
    /// User prompt, queued/steer marker, system notice — plain styled lines.
    Marker(Vec<Line<'static>>),
    /// User-submitted message. Non-streaming: the markdown body is
    /// pre-rendered at submit time and held in `rendered`. Mirrors the
    /// `Assistant` block's structure so both share the `❯ label:` +
    /// 4-space-indented body layout.
    User { rendered: Vec<Line<'static>> },
    /// Assistant text output. While streaming (`done == false`) the raw text is
    /// shown as plain lines for low latency. On turn completion the text is
    /// rendered as markdown exactly once, then `done` flips to `true`.
    Assistant {
        raw: String,
        rendered: Vec<Line<'static>>,
        done: bool,
    },
    /// Collapsible reasoning/thinking block (plain text, click-to-expand).
    Thinking {
        text: String,
        collapsed: bool,
        sealed: bool,
    },
    /// Collapsible compaction-summary block (plain text, click-to-expand).
    /// Mirrors Thinking: click-to-expand. While `streaming` is true the block
    /// is expanded and its `text` grows with each `CompactionDelta` so the user
    /// sees the summary as it is generated. The final `Compaction(summary)`
    /// event finalizes it (full text + collapsed).
    Compaction {
        text: String,
        collapsed: bool,
        streaming: bool,
    },
    /// One assistant turn's tool activity, folded into a three-level
    /// drill-down ladder: turn → step → function call.
    /// Every user input (submit, consumed steer, consumed queued prompt)
    /// owns one group anchored below its echo; intervening Say,
    /// image, marker, or subagent blocks do not split it. A Step is Thinking
    /// plus every function call until the next Thinking run. The group renders ONE
    /// clickable `▸ N Steps` row at col 0 (folded by default, always
    /// user-controlled); opening it lists the step rows, opening a step
    /// reveals its thinking plus a `N Function calls` aggregation row, and
    /// opening that row reveals the individual calls. Opening a call reveals
    /// only that call's result. No streaming event opens or closes any level:
    /// user toggles persist exactly as clicked.
    /// `progress_active` drives the group-row animation until Say begins and
    /// cannot be reactivated after non-empty Say output exists.
    /// TURN LIVE REGION: while the turn runs (`progress_active == true`) and
    /// has steps, the CURRENT (last, in-flight) step is NOT part of the
    /// ladder — the ladder renders SETTLED history only
    /// (`steps::settled_steps`), and the in-flight step streams in the TURN
    /// LIVE REGION emitted by `flatten_with` DIRECTLY BELOW the running
    /// ladder (above any later blocks), as a `> streaming` header plus the
    /// step's detail rows (`chat_live_turn.rs`). While the FIRST step is
    /// still streaming the block itself renders ZERO rows — the region is
    /// the turn's only surface. The region collapses to its `▸ streaming`
    /// header on click / Ctrl+L (`ChatView::live_collapsed`) and disappears
    /// the moment progress settles (Say's first chunk, run end, new turn),
    /// leaving the step inside the ladder history.
    /// ADJACENT-pair merge: when this group's next block is its turn's Say,
    /// the standalone `N Steps` row is replaced by one merged header
    /// `{❯|▸} Say(n step{s}): <say first line>` that both toggles the
    /// ladder and previews the Say; the spinner survives on that row while
    /// the Say streams last, and the closed pair emits no trailing blank
    /// (the Say body follows directly). Clicking the merged header toggles
    /// the ladder exactly like the `N Steps` row did.
    /// Ctrl+L resets every disclosure level.
    StepGroup {
        steps: Vec<Step>,
        open: bool,
        progress_active: bool,
    },
    /// Inline image attachment rendered as half-block ASCII art.
    /// `filename` is the display name; `rendered` is the pre-computed
    /// half-block `Line` set (empty when rendering failed → placeholder).
    Image {
        filename: String,
        rendered: Vec<Line<'static>>,
    },
    /// Foldable subagent block. Clicking its row enters the subagent's
    /// perspective (ctx-switch) showing its child `view` as the full body plus
    /// its own context stats. The row always renders as a single clickable
    /// line with running/done/failed status — no inline expansion. The
    /// disclosure lives ONE level up: every maximal contiguous run of
    /// `Subagent` blocks opens with a `> subagents` / `▸ subagents` group
    /// header row (`SUBAGENT_GROUP_LABEL`, styled like the TURN LIVE REGION
    /// header); while the view's disclosure is collapsed (the user's
    /// `subagents_collapsed`, or the compaction auto-fold holding for the
    /// runs above the newest `Compaction` block) the run's rows are NOT
    /// rendered at all (header only), otherwise every row renders with full
    /// detail — status, duration, ` [→ view]` and the summary. Clicking the
    /// group header toggles all runs of the focused view at once; clicking a
    /// visible row enters that subagent.
    Subagent {
        id: String,
        child_session_id: String,
        kind: String,
        prompt: String,
        view: ChatView,
        done: bool,
        ok: bool,
        cancelled: bool,
        summary: String,
        started_at_ms: i64,
        elapsed_ms: Option<u64>,
    },
    /// Background shell block launched via `bash(background: true)` /
    /// `powershell(background: true)`. Compact one-line status row; contiguous
    /// runs above the newest `Compaction` block auto-fold to `▸ bg shells`.
    BgShell {
        id: String,
        command: String,
        done: bool,
        ok: bool,
        cancelled: bool,
        exit_code: Option<i32>,
        summary: String,
        started_at_ms: i64,
        elapsed_ms: Option<u64>,
    },
    /// Read-only context card. Rendered on replay from the persisted
    /// `handoff_plan` meta (plan text, or a clear-context seed's preserved
    /// reply). `raw` holds the original markdown source so the plan editor
    /// can edit it; `rendered` is the pre-computed markdown rendering for
    /// display. Purely informational — never an input block.
    Plan {
        rendered: Vec<Line<'static>>,
        raw: String,
    },
}

/// The `/sidecar` Q/A panel state, held OUTSIDE `blocks` (field
/// `ChatView::sidecar`). It is ephemeral display state, not a transcript
/// block: it must never perturb the streaming invariants on `blocks`
/// (reasoning/text delta tail-merging, tool-group tail merge, finalize).
/// Display-only — sidecar content frames are never persisted; the
/// conversation's cost reaches the parent and the durable layer via tagged
/// `SidecarUsage` (cost only, never the parent's ctx). The panel renders
/// ZERO lines in the flat transcript (the focused body is swapped in by
/// `compute_display`; `chat::sidecar::purge` clears the field on exit).
#[derive(Default, Clone, Debug, PartialEq)]
pub struct SidecarPanel {
    pub id: String,
    pub question: String,
    /// The panel's own nested transcript. `Box` breaks the type recursion
    /// (the panel is held by value in `ChatView::sidecar`).
    pub view: Box<ChatView>,
    pub done: bool,
    pub ok: bool,
    pub answer: Option<String>,
    pub total_tokens: u64,
    pub rounds: u32,
    pub started_at_ms: i64,
    pub elapsed_ms: u64,
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct ChatView {
    /// Current task is owned by OpenCoder Server.
    pub remote: bool,
    pub attempt_snapshot: Option<AttemptSnapshot>,
    pub blocks: Vec<ChatBlock>,
    pub agent: String,
    pub status: String,
    /// The LIVE session's model id (`provider/model` or bare) that requests
    /// actually use — synced from the resumed session config, `/model`
    /// switches (save + session-only) and `ModelSwitch` events. The top body
    /// title renders this (config default only as an empty-state fallback),
    /// so the displayed name can never diverge from the model on the wire.
    /// Empty on remote/agent-server views (the title shows `Server · agent`).
    pub model: String,
    /// Legacy Shared model for this session, including session-only choices.
    pub shared_model: String,
    /// Session-only Act/Plan models. None preserves legacy-row inheritance.
    pub model_overrides: Option<opencoder_store::SessionModelOverrides>,
    /// Start of the currently-running provider/model round. Display-only:
    /// this value never becomes a persisted model message or prompt content.
    /// While `Some`, `[call cost]` counts up live. Cleared on `LlmRoundEnd`
    /// (transferring the final value to `frozen_round_ms`), `Done`, `Error`.
    pub llm_round_started_at_ms: Option<i64>,
    /// Frozen final elapsed of the most recent completed LLM round. Set by
    /// `LlmRoundEnd`, cleared by the next `LlmRoundStart` (reset), `Done`,
    /// `Error`. While `llm_round_started_at_ms` is `None` and this is `Some`,
    /// `[call cost]` holds the frozen value so the timer stays visible during
    /// inter-round tool execution instead of disappearing.
    pub frozen_round_ms: Option<u64>,
    /// Session-lifetime real token consumption, accumulated from
    /// `LlmUsage` events (provider-reported `total_tokens`, one per
    /// assistant message that carried usage) plus replayed message usage.
    /// INCLUDES subagent consumption: live rounds arrive wrapped in
    /// `SubagentChild` and are added here as well as into the child view;
    /// replay adds each reconstructed child view's total. INCLUDES sidecar
    /// spend: the child's rounds arrive as tagged `SidecarUsage` frames
    /// (cost only — see `real_context_tokens`). Focused child views still
    /// show only their own spend. Display-only: drives the bottom-left
    /// `[tok cost]` corner label.
    pub tokens_total: u64,
    /// Provider-truth context size of the most recent completed LLM round
    /// (`total_tokens` from the latest `LlmUsage`, verbatim). When `Some`,
    /// the status bar's `ctx (used/limit)` shows this — there is no
    /// local-estimate fallback, so `None` (no usage-carrying round yet)
    /// renders `—` and 0%. Kept stale across `ModelSwitch` / `Compaction`
    /// / `TranscriptReset` until the next round reports fresh usage; resume
    /// rebuilds it from persisted message usage. Never set from subagent
    /// rounds or sidecar usage: a child's context (and the sidecar's
    /// borrowed snapshot + Q/A) is not part of this view's window.
    pub real_context_tokens: Option<u64>,
    /// First block belonging to the currently admitted top-level turn. A
    /// reliable completed-text event uses this floor to repair any parent
    /// `TextDelta` chunks dropped by the bounded worker channel without ever
    /// overwriting an Assistant block from an earlier turn.
    pub turn_block_start: usize,
    /// Index of the Say block the CURRENT run opened last (`append_text_delta`
    /// sets it on every new Assistant push; a Say closes its turn and advances
    /// `turn_block_start` above it, so the floor alone cannot tell "this run's
    /// Say" from "the previous turn's Say" apart). `reconcile_completed_assistant`
    /// consumes it: present → repair that block in place; absent (every
    /// `TextDelta` of the run was shed) → INSERT a recovered Say, never
    /// overwrite the earlier turn's answer. Cleared on turn admission and by
    /// the whole-view rebuilds (`rebuild_after_reset` replaces the view).
    pub round_assistant_idx: Option<usize>,
    /// Verbatim echo of the currently admitted turn's user input (submit,
    /// steer consumption, or queue consumption). `TranscriptReset` rebuilds
    /// the whole view from the folded transcript, which can land before the
    /// in-flight prompt is recorded — without this memory the user boundary
    /// of the running turn would be wiped and its ladder would render
    /// orphaned (the "steps of the next turn glued onto the previous one"
    /// regression). Clear-context rebuilds re-push it below the rebuilt
    /// blocks; compaction rebuilds keep only the summary and clear it.
    /// Cleared on `Done`/`Error`.
    pub pending_turn_echo: Option<String>,
    /// Whether the user has submitted at least one prompt since session start
    /// (or last TranscriptReset). Gates the in-body tutorial: the welcome text
    /// hides once the user has interacted, even if the first submission was a
    /// bare control command that does not add a transcript block.
    pub submitted: bool,
    /// Pending steer inputs mirrored from the store, owned by this view so the
    /// `SteerConsumed` handler can resolve seq -> prompt text and drop the row
    /// in one place. The single source of truth for steer display state.
    pub steer_items: Vec<(i64, String)>,
    /// Hard-interrupt latch: set by every hard cancel (`cancel_running_turn`)
    /// and cleared only by an EXPLICIT user submit (the composer's Enter in
    /// `app_submit`, the queue-panel `>` submit-now click) or by replacing the
    /// whole view (`switch_session`, remote snapshot, reset rebuild). While
    /// latched, the idle Done boundary still re-syncs the queue/steer mirrors
    /// from the store (the panel keeps showing the rows) but NEVER arms the
    /// `drain_pending` auto-drain, and the stranded-admit re-kick is
    /// suppressed: queued input after a cancel waits for the user instead of
    /// silently committing work they just stopped. Invariant: latched implies
    /// the loop's `drain_pending` is false.
    pub interrupt_latched: bool,
    /// Number of subagents currently in flight (SubagentStart seen, no matching
    /// SubagentEnd yet). Surfaced in the status bar as a live "running" badge so
    /// concurrent dispatch is visible.
    pub subagents_running: u32,
    /// Total subagents dispatched this session (running + completed).
    pub subagents_total: u32,
    /// Number of background shells currently in flight (`BgShellStart` seen,
    /// no matching `BgShellEnd` yet). Surfaced in the status bar as `bg: N`
    /// and gated alongside `subagents_running`.
    pub bg_shells_running: u32,
    /// Total background shells launched this session (running + completed).
    pub bg_shells_total: u32,
    /// Two-click confirm state of the `\u{2715} cancel` subagent row button
    /// (`subagent_cancel`): the child whose button was clicked first, and
    /// when. A second click on that child inside the window fires the
    /// cancel and clears this; any other click re-arms on its own child.
    /// Transient view state, never persisted or replayed.
    pub cancel_arm: Option<crate::subagent_cancel::CancelArm>,
    /// Estimated tokens consumed by this view's own transcript (excludes
    /// child subagent tokens, which live on the child ChatView). Used to
    /// show context stats when viewing a subagent's perspective.
    pub context_used: u64,
    /// Explicitly saved annotation text (from /annotation editor).
    pub annotation_text: Option<String>,
    /// First non-empty, non-slash user prompt — used to prefill the
    /// annotation editor when no explicit annotation has been saved.
    pub first_prompt: Option<String>,
    /// Whether the sidecar interaction box is focused (body swapped for the
    /// sidecar panel's nested view, mode chip reads `sidecar`). Mutually
    /// exclusive with a subagent focus: sidecar Enter routes to the sidecar
    /// actor, never to the parent's steer/queue paths. Display-only state —
    /// never persisted, cleared on `/task` switches.
    pub sidecar_focus: bool,
    /// Completed/total one-shot remote subtasks registered on this session
    /// (drives the `[sub x/x]` bottom-border badge; 0/0 hides it).
    pub subtask_done: u32,
    pub subtask_total: u32,
    /// Whether this view's TURN LIVE REGION is collapsed to its header row
    /// (`chat_live_turn.rs`). The region streams the running turn's current
    /// step INLINE below the running ladder (inside `flatten_with`), so its
    /// disclosure is view state, not block state: `false` (the `Default`)
    /// renders the `> streaming` header plus the current step's detail rows;
    /// `true` renders the `▸ streaming` header row only. Re-armed (`false`) on
    /// every newly-admitted running turn; collapsed by click and Ctrl+L.
    pub live_collapsed: bool,
    /// Whether this view's SUBAGENT GROUPS are collapsed to their header
    /// rows (see the `Subagent` variant). Like the Thinking fold this is the
    /// user's sticky disclosure choice for the transcript, NOT per-turn
    /// state: `false` (the `Default`) renders every maximal contiguous run
    /// of `Subagent` blocks as a `> subagents` group header followed by the
    /// run's `⤷ subagent …` rows (duration, ` [→ view]`, summary); `true`
    /// renders only the `▸ subagents` header per run — no row at all, so the
    /// line count shrinks by one per hidden block. It is view-wide (one
    /// toggle folds every run of the focused view at once), toggled by the
    /// group header click (`toggle_subagents`), set by Ctrl+L
    /// (`collapse_all_collapsible`, which never re-expands) and NEVER
    /// re-armed by `begin_turn` — it persists across turns.
    pub subagents_collapsed: bool,
    /// Whether the COMPACTION AUTO-FOLD holds: every subagent run ABOVE the
    /// newest `Compaction` block defaults to its collapsed `▸ subagents`
    /// header row (the folded history's cards should not clutter the
    /// post-compaction transcript), while runs after the summary — including
    /// every subagent started later — stay expanded. Armed by compaction
    /// only (`finalize_compaction` and the compacting transcript rebuilds);
    /// the first group-header click (`toggle_subagents`) clears it, so the
    /// user's explicit disclosure choice always wins over the auto-fold.
    /// The runs it covers are resolved at render time
    /// (`subagent_auto_fold_boundary`), never stored per block.
    pub subagents_auto_folded: bool,
    /// Whether the queued/steer list (the `queue_panel` between the body and
    /// the composer) is folded away. `false` (the `Default`) is the expanded
    /// state. The fold glyph on the body block's bottom-left `[tok cost]`
    /// corner title (`> ` expanded / `▸ ` collapsed) shows only while at
    /// least one pending item (steer + queue) exists and plan mode is NOT
    /// active; clicking that glyph (`queue_toggle_btn`) calls
    /// `toggle_queue_panel`. When the pending count returns to 0 the flag
    /// auto-rearms to expanded (`app_display::rearm_queue_fold`), so the
    /// next arriving item is always visible. Live UI state, never persisted.
    pub queue_collapsed: bool,
    /// The `/sidecar` Q/A panel while it is open (never inside `blocks` —
    /// see `SidecarPanel`). Cleared on exit (ESC / Ctrl+L) and on `/task`
    /// switches; `None` plus `sidecar_focus == false` is the closed state.
    pub sidecar: Option<SidecarPanel>,
    /// Session-only `/model` picks queued while a turn runs, in submission
    /// order. Each is already committed to the display (`queue_session_switch`)
    /// and leaves the list when the runner's `ModelOverrideApplied` confirms
    /// it; a refusal restores the snapshot stored with it. Display-only
    /// bookkeeping, never persisted; a whole-view rebuild starts it empty.
    pub pending_model_picks: VecDeque<PendingModelPick>,
    /// The "the next request uses it" hint of a mid-turn `/config` save until
    /// the runner's `ConfigReloadApplied` verdict arrives (`None` then). Like
    /// the pending picks' notices it is TRANSIENT UI, never a transcript
    /// marker: an applied reload simply drops it. A whole-view rebuild starts
    /// it `None`.
    pub pending_config_notice: Option<Line<'static>>,
    #[doc(hidden)]
    pub dirty: crate::chat_dirty::ChatDirtyState,
}

/// Locates a `Thinking` block's header line for mouse hit-testing.
/// `header_line_idx` is the index within `ChatView::flatten()` of the block's
/// header line; `block_idx` is its index in `ChatView::blocks`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThinkingHeader {
    pub block_idx: usize,
    pub header_line_idx: usize,
}

/// Locates a `Subagent` block's header line for mouse hit-testing. Only
/// reported while the block's group is expanded (the view's
/// `subagents_collapsed`, or the compaction auto-fold holding for the runs
/// above the newest `Compaction` block
/// == false`) — collapsed, the row is not rendered, so no target exists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubagentHeader {
    pub block_idx: usize,
    pub header_line_idx: usize,
}

/// Locates the `> subagents` / `▸ subagents` group header line — the one row
/// every maximal contiguous run of `ChatBlock::Subagent` blocks opens with —
/// for mouse hit-testing: clicking it toggles every run of the view between
/// its rows and the collapsed header-only shape (`ChatView::toggle_subagents`).
/// `header_line_idx` is its index within `ChatView::flatten()`; the header
/// always renders, so a run keeps its target while collapsed (a later run's
/// index shifts with the rows hidden above it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubagentGroupHeader {
    pub header_line_idx: usize,
}

/// Locates the TURN LIVE REGION's `> streaming` / `▸ streaming` header line (the
/// first row the region emits inside `flatten_with`, right below the
/// running ladder) for mouse hit-testing: clicking it toggles the region
/// between its detail rows and the collapsed header-only shape
/// (`ChatView::toggle_live_region`). `block_idx` is the RUNNING
/// `StepGroup`'s index in `ChatView::blocks`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveHeader {
    pub block_idx: usize,
    pub header_line_idx: usize,
}

/// One step inside a `ChatBlock::StepGroup`: one Thinking run (as rendered
/// markdown lines) plus every function call before the next Thinking run.
/// The step's row renders only while the enclosing turn is open; its
/// content (thinking + calls aggregation row) is visible only while the
/// step is open; individual call rows additionally require `calls_open`;
/// a single call's result additionally requires `ToolCall::expanded`.
/// While the turn runs, the LAST (in-flight) step is rendered by the TURN
/// LIVE REGION with its details forced open (`chat_live_turn.rs`) — without
/// mutating these flags; the ladder itself hides it until it settles
/// (`steps::settled_steps`).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// Sanitized source accumulated from live reasoning deltas. Keeping the
    /// source avoids lossy rendered-text round trips (notably trailing
    /// whitespace and Markdown delimiters) before each re-render.
    pub thinking_raw: String,
    /// Rendered markdown of the round's thinking. Empty when the round went
    /// straight to tools. A round with tools NEVER leaves a standalone
    /// `Thinking` block behind — its reasoning is absorbed here (see
    /// `steps::absorb_pending_thinking`).
    pub thinking: Vec<Line<'static>>,
    /// Whether `thinking_raw` has advanced beyond `thinking`. Steps that are
    /// not visible (folded ladder, outside the live region) only append
    /// source; materialization re-renders the markdown once, avoiding an
    /// O(n²) full re-render on every hidden delta.
    pub thinking_dirty: bool,
    pub calls: Vec<ToolCall>,
    /// Whether this step's Thinking content + calls aggregation row render.
    pub open: bool,
    /// Whether this step's individual function-call rows render. Requires
    /// `open`; each call result remains independently collapsible.
    pub calls_open: bool,
    /// Whether this step's streaming thinking has been accounted into
    /// `context_used` already (mirrors the top-level `Thinking::sealed`
    /// flag). Rendered on demand by `steps::render_step_thinking`, sealed once
    /// per step at round finalize.
    pub sealed: bool,
}

/// One tool call inside a step of a `ChatBlock::StepGroup`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    /// `▸ name args` header line, shown on the call's row.
    pub header: Line<'static>,
    /// Sanitized output lines, shown while the call is expanded.
    pub output: Vec<Line<'static>>,
    pub started_at_ms: Option<i64>,
    /// `None` while the call is still running — drives call timing/output
    /// state only; call completion is not a Step boundary.
    pub elapsed_ms: Option<u64>,
    /// Show this call's `output` under its header. Requires the enclosing
    /// step to be open. Toggled by clicking the call's header row; reset by
    /// `collapse_all_collapsible`.
    pub expanded: bool,
}

/// Exact text prefixes of a `StepGroup`'s step row (`❯ Step(n)` when the
/// step is open, `▸ Step(n)` when collapsed). Declared here so copy-mode's
/// structured cleaner matches the render shape at compile time.
pub(crate) const STEP_ROW_OPEN_PREFIX: &str = "\u{276f} Step(";
pub(crate) const STEP_ROW_CLOSED_PREFIX: &str = "\u{25b8} Step(";

/// Exact text prefixes shared by the turn row (`❯ N Steps` / `▸ N Steps`)
/// and the per-step calls aggregation row (`❯ N Function calls` /
/// `▸ N Function calls`). The trailing space is part of the prefix.
pub(crate) const GROUP_ROW_OPEN_PREFIX: &str = "\u{276f} ";
pub(crate) const GROUP_ROW_CLOSED_PREFIX: &str = "\u{25b8} ";

/// Locates one clickable row inside a `StepGroup` — the turn row, a step
/// row, a calls aggregation row, or a function-call header row — for mouse
/// hit-testing. `call_idx` is the block's flat *visible-target index*: the
/// row's position among the group's currently rendered rows (see
/// `visible_targets`). Clicking toggles exactly that target (turn fold,
/// step fold, calls list, or single-call result), leaving siblings untouched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolCallHeader {
    pub block_idx: usize,
    pub call_idx: usize,
    pub header_line_idx: usize,
}

/// Locates a `Compaction` block's header line for mouse hit-testing.
/// Mirrors `ThinkingHeader`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompactionHeader {
    pub block_idx: usize,
    pub header_line_idx: usize,
}

/// Prepend a fixed-width indent to each line's existing spans, producing a
/// new owned `Vec<Line>` suitable for `flatten_with`. Used by the
/// `Assistant`, `User`, and `Image` flatten arms so they share one
/// indented-body implementation.
pub(super) fn indented(rendered: &[Line<'static>], width: usize) -> Vec<Line<'static>> {
    let indent = Span::raw(" ".repeat(width));
    rendered
        .iter()
        .map(|l| {
            let mut spans = vec![indent.clone()];
            spans.extend(l.spans.iter().cloned());
            Line::from(spans)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttemptSnapshot {
    pub start: usize,
    pub blocks: Vec<ChatBlock>,
    pub context_used: u64,
    pub assistant: Option<usize>,
}

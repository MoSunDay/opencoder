// stepsBlock.jsx — THREE-LEVEL drill-down ladder for `steps` turns.
// reduce.js folds every non-task tool call into {kind:'steps',
// role:'assistant', steps:[{thinking, calls:[toolCall,…]}]} — the SPA port
// of the TUI's ChatBlock::StepGroup ladder (crates/tui/src/chat_steps.rs).
// Interaction model — USER-CONTROLLED ladder, FOLDED by default (Say stays
// the primary output; the ladder is a drill-down, not the reading surface):
//   L0  ❯ 2 Steps [running|error]  ← TURN Collapse (ghost), CLOSED by
//         default and the ONLY thing a folded steps bubble renders; running
//         from reasoning/tool activity until Say begins, then red on any
//         error. L0 is fully UNCONTROLLED (no useState, no auto effects):
//         antd keeps its own open state across streaming rerenders, so a
//         user-opened ladder survives them. While the ladder runs it lists
//         SETTLED history only — the in-flight LAST step streams in the
//         live region below and is sliced off the count (`N-1`, zero rows
//         for the first step); the whole row RETIRES the moment a Say
//         starts streaming (SayStreamingContext) and returns on seal.
//         With the turn's own Say: the header becomes the Say row
//           `❯ N Steps: {first-line preview}` and the running tag
//           rides THERE (driven by sayActive, the sayStreaming ladder flag)
//           until the sub-turn's ladder ends.
//   TURN LIVE REGION — NOT part of this bubble at all: while a turn runs
//         (`ladderRunning`), its LAST step streams in a SEPARATE live
//         region chat.jsx mounts INSIDE the transcript scroll container,
//         right after the message list (SAME scrollbar, plain transcript
//         flow — still never inside a bubble, never inside the ladder),
//         via `TurnLiveRegion` below: thinking + this step's call rows,
//         rendered by the SAME `ToolContent` rows as the ladder's L3
//         (aggregate row skipped so the rows list directly; per-call
//         `running` tags stream in place; input AND result both behind the
//         call's default-closed collapse — 收起, ladder-identical). STEPS
//         ONLY: the STREAMING Say never enters the region — chat.jsx
//         renders the reducer's pendingSay as RAW text in the same
//         transcript flow above it (it lands as a message at flush; the
//         `💬 Say` marker is banned from live surfaces). When running
//         retires (the turn settles) the region clears and the step lives
//         only inside the turn's folded ladder; if the next turn is already
//         running the region simply shows it. Gated ONLY on running state —
//         zero coupling with any ladder's disclosure
//         (opening L0 never changes it; TUI parity with chat_live_turn.rs)
//         — and cleared the moment a Say starts streaming (same frame the
//         ladder retires; the Say's first chunk disarms the progress).
//   L1    ❯ Step(1) [error]        ← per-step Collapse (uncontrolled);
//         red tag when any of THIS step's calls failed
//   L2      💭 Thinking (text)      ← thinking renders DIRECTLY (mono grey
//         paragraph + label line) — no ghost collapse inside a step
//          ❯ 1 Function call       ← calls-AGGREGATE Collapse (ghost,
//         uncontrolled)
//   L3        🔧 bash · 1.2s        ← per-call Collapse (input/result)
// Clicking L0 reveals the step rows, clicking a step reveals its thinking
// and calls aggregate, opening that aggregate reveals call rows, and clicking
// one call reveals only that call's result. Ctrl+L / ⤒ 收起 remount the
// bubbles (epoch key in transcript.jsx), which resets the user-open state
// together with the uncontrolled levels below it.
// Only the Say's single-line preview enters this component (inside the
// header label above); the Say BODY never does: reduce.js keeps it as a
// sibling segment and bubbleItems.js places both segments in the same visual
// Turn, transcript.jsx renders the full text below this component.
// ThinkContent stays exported for
// transcript.jsx's independent `think` turns (history/defense only — the
// live path streams reasoning straight into steps); ToolContent remains
// for the L3 rows, flat `tool` turns (task handles) AND the live preview
// (identical rows everywhere). The import is one-way (transcript →
// stepsBlock), no cycle.

import { createContext, memo, useContext, useEffect, useMemo, useState } from 'react';
import { Collapse, Tag, Typography } from 'antd';
import { fmtDuration } from './format.js';
import { formatRunDuration } from './chat/sessionStatus.js';
import { ladderTurnRunning, settledSteps, turnHasSay } from './steps/ladder.js';
import { sayPresentation } from './transcript/markdown.js';
import { summarizeToolInput } from './transcript/toolSummary.js';
import { MONO_VAR } from './ui/mono.js';
import { ImageLightbox } from './ui/imageLightbox.jsx';
import { safeImagesOf } from './ui/imageSrc.js';
import { TuiSpinner } from './ui/tuiSpinner.jsx';

const { Text, Paragraph } = Typography;

// One disclosure glyph, changing with the actual state (TUI ▸ / ❯).
// A literal glyph in the label plus antd's default icon produced two arrows.
// Exported for the subagent blocks (subagentBlock.jsx), so every collapsible
// row of the transcript — ladder levels and subagent headers alike — shows
// the same ❯ / ▸ glyph.
export const disclosureIcon = ({ isActive }) => <span aria-hidden="true">{isActive ? '❯' : '▸'}</span>;

/// Whether a Say is STREAMING right now (the reducer's pendingSay is
/// non-blank). Provided by TranscriptView from chat.jsx's stream state so
/// every ladder in the list retires together — the flag is transcript-wide
/// (one streaming Say per stream), not a property of any single turn.
/// Default false keeps standalone mounts (tests, defensive `steps` rows)
/// on the settled rendering.
export const SayStreamingContext = createContext(false);

/// Reasoning row for standalone `think` turns (pure-text rounds): ghost
/// collapse, renders even with empty text so a reasoning-only frame still
/// leaves a visible trace (old ThinkTurn feel). NOT used inside steps —
/// step thinking renders directly (see StepCollapse).
export const ThinkContent = memo(function ThinkContent({ turn }) {
  return (
    <Collapse
      expandIcon={disclosureIcon}
      size="small"
      ghost
      items={[{
        key: 'think',
        label: <span style={{ fontSize: 12 }}>💭 Thinking</span>,
        children: (
          <Paragraph
            style={{
              fontFamily: MONO_VAR, fontSize: 12,
              whiteSpace: 'pre-wrap', color: 'var(--oc-text-tertiary)', marginBottom: 0,
            }}
          >
            {turn.text || ''}
          </Paragraph>
        ),
      }]}
    />
  );
});

/// Tool row: 🔧 name · duration, red error tag, input/output paragraphs
/// inside the collapse (old ToolTurn, minus the outer margins the bubble
/// padding now provides). Used as the L3 row inside the ladder, the flat
/// rows of the live preview, and for flat `tool` turns (task handles) —
/// semantics unchanged. While the call is still running (`output === null`)
/// a small processing `running` tag rides the label (TUI per-call spinner
/// parity); it disappears once the output lands. The collapse stays
/// UNCONTROLLED at every call site: its disclosure is pure local state.
function ToolResultImages({ images }) {
  const [lightboxSrc, setLightboxSrc] = useState(null);
  const safe = useMemo(() => safeImagesOf(images), [images]);
  if (!safe.length) return null;
  return (
    <div style={{ marginTop: 6 }}>
      {safe.map((src, idx) => (
        <img
          key={`tool-img-${idx}`}
          className="oc-chat-image"
          src={src}
          alt="[tool image]"
          style={{ cursor: 'zoom-in' }}
          onClick={() => setLightboxSrc(src)}
        />
      ))}
      <ImageLightbox open={!!lightboxSrc} src={lightboxSrc || ''} alt="工具图片" onClose={() => setLightboxSrc(null)} />
    </div>
  );
}

export const ToolContent = memo(function ToolContent({ turn }) {
  const dur = fmtDuration(turn.durationMs);
  const name = turn.name || 'tool';
  const summary = useMemo(() => summarizeToolInput(turn.input, name), [turn.input, name]);
  const hasOutput = typeof turn.output === 'string' && turn.output.length > 0;
  const outputText = turn.output === null
    ? '执行中…'
    : (hasOutput ? turn.output : '(无输出)');
  return (
    <Collapse
      className="oc-tui-tool-collapse"
      expandIcon={disclosureIcon}
      size="small"
      ghost
      items={[{
        key: 'tool',
        label: (
          <span className="oc-tui-tool-label" style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
            <span className="oc-tui-tool-name">{name}</span>
            {summary ? <span className="oc-tui-tool-summary">{summary}</span> : null}
            {dur ? <span className="oc-tui-tool-dur"> · {dur}</span> : null}
            {turn.isError ? <Tag color="red" style={{ marginLeft: 8 }}>error</Tag> : null}
            {turn.output === null ? (
              <span className="oc-tui-running" style={{ marginLeft: 8 }}>
                <TuiSpinner />
                <span>running</span>
              </span>
            ) : null}
          </span>
        ),
        children: (
          <>
            <Paragraph
              className={`oc-tool-block-pre oc-tui-tool-output${turn.isError ? ' oc-tui-tool-output--err' : ''}`}
              style={{ fontFamily: MONO_VAR, fontSize: 12, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', marginBottom: 0 }}
            >
              {outputText}
            </Paragraph>
            <ToolResultImages images={turn.images} />
          </>
        ),
      }]}
    />
  );
});

/// Step thinking, L2: a small `💭 Thinking` label line + the text DIRECTLY
/// as a mono grey paragraph — no collapse of its own (drilling into the
/// step already paid the click; burying the text one level deeper would
/// hide the round's reasoning behind a fourth click).
function StepThinking({ text }) {
  return (
    <div className="oc-tui-thinking-block">
      <div className="oc-tui-thinking-label" style={{ fontFamily: MONO_VAR }}>💭 Thinking</div>
      <Paragraph
        className="oc-tui-thinking-body"
        style={{
          fontFamily: MONO_VAR, fontSize: 12,
          whiteSpace: 'pre-wrap', color: 'var(--oc-text-tertiary)', marginBottom: 0,
        }}
      >
        {text}
      </Paragraph>
    </div>
  );
}

/// The call rows: one row per call — the SAME `ToolContent` collapse for
/// the ladder's L2 aggregate and for the TURN LIVE REGION's flat preview
/// (ladder-identical L3 rows: 🔧 name · dur label, input + result both
/// inside the default-closed collapse).
function CallRows({ calls }) {
  return calls.map((call, ci) => (
    <ToolContent key={(call && call.id) || 'call:' + ci} turn={call} />
  ));
}

/// The step BODY shared by the L1 row and the live preview: the step's
/// thinking rendered directly, followed by its calls. Inside the ladder the
/// calls sit behind the `N Function call(s)` aggregate (closed until
/// clicked); the preview passes `flatCalls` so the call rows list directly
/// (the aggregate row is skipped — ladder-identical rows, one level less).
/// Every collapse here is uncontrolled.
function StepBody({ step, flatCalls = false }) {
  const list = (step && Array.isArray(step.calls)) ? step.calls : [];
  const thinking = step && typeof step.thinking === 'string' ? step.thinking : '';
  return (
    <>
      {thinking ? <StepThinking text={thinking} /> : null}
      {list.length ? (flatCalls ? (
        <CallRows calls={list} />
      ) : (
        <Collapse
          className="oc-tui-calls-collapse"
          expandIcon={disclosureIcon}
          size="small"
          ghost
          items={[{
            key: 'calls',
            label: (
              <span className="oc-tui-calls-header" style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
                {list.length} Function call{list.length === 1 ? '' : 's'}
              </span>
            ),
            children: <CallRows calls={list} />,
          }]}
        />
      )) : null}
    </>
  );
}

/// One step row (L1 → L2): label `❯ Step(k)` (+ red error tag when any of
/// the step's calls failed), children = the shared StepBody. Uncontrolled:
/// the user opens it and streaming rerenders leave the state alone.
const StepCollapse = memo(function StepCollapse({ step, index }) {
  const k = index + 1;
  const list = (step && Array.isArray(step.calls)) ? step.calls : [];
  const failed = list.some((c) => c && c.isError);
  return (
    <Collapse
      className="oc-tui-step-collapse"
      expandIcon={disclosureIcon}
      size="small"
      ghost
      items={[{
        key: 'step:' + k,
        label: (
          <span className="oc-tui-step-row" style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
            Step({k})
            {failed ? <Tag color="red" style={{ marginLeft: 8 }}>error</Tag> : null}
          </span>
        ),
        children: <StepBody step={step} />,
      }]}
    />
  );
});

/// The STREAMING SAY — the reducer's pendingSay rendered INSIDE the
/// transcript scroll flow (BEFORE the live region): plain raw text (mono 12,
/// pre-wrap, tertiary), no marker; the flush boundary turns it into a message
/// in the list above and drops this block. Shares the scrollbar by living in
/// the same scroll container (chat.jsx).
/// chat.jsx's derivation, shared by every transcript flow: a Say is
/// streaming while `pendingSay` holds non-blank text — the running ladders
/// and the live region retire with it until the Say seals (TUI parity).
export function sayStreamingOf(pendingSay) {
  return typeof pendingSay === 'string' && pendingSay.trim().length > 0;
}

export const StreamingSay = memo(function StreamingSay({ text }) {
  if (!text) return null;
  return (
    <div data-turn-streaming-say-wrap className="oc-tui-streaming-say-wrap">
      <div
        data-turn-streaming-label
        className="oc-tui-say-streaming-header"
        style={{ fontFamily: MONO_VAR }}
      >
        <span className="oc-tui-say-prefix">{'❯ Say:'}</span>
        <TuiSpinner className="oc-tui-spinner oc-tui-say-spinner" />
      </div>
      <div
        data-turn-streaming-say
        className="oc-tui-say-body oc-tui-streaming-say-body"
        style={{ fontFamily: MONO_VAR }}
      >
        {text}
      </div>
    </div>
  );
});

/// The TURN LIVE REGION component — chat.jsx mounts it INSIDE the transcript
/// scroll container, right AFTER the message list, so it SHARES the scrollbar
/// with the transcript (plain flow below the bubbles: visibly a DIFFERENT
/// thing from the Say/Step messages, yet not a separate panel — never inside
/// a bubble, never inside the ladder).
/// ONE payload: the NEWEST still-running steps turn's current (last) step —
/// thinking + its call rows laid out flat, so the running call and its
/// `running` tag stream in place. STEPS ONLY: the STREAMING Say never enters
/// the region — it streams as RAW text in the transcript flow above it
/// (chat.jsx renders the reducer's pendingSay as a sibling block) and lands
/// in the message list at FLUSH time (round end / next tool or thinking
/// activity / terminal settle / new input).
/// The region clears on settle. Gated ONLY on running state — it never
/// reacts to any ladder's opening or folding. Its body is keyed by the
/// running turn's array position: streaming rerenders keep the collapse
/// state, while a new turn (or a settle followed by a new run) remounts
/// expanded.
export const TurnLiveRegion = memo(function TurnLiveRegion({ turns, sayStreaming = false }) {
  const found = findRunningStepsTurn(turns, sayStreaming);
  if (!found || !found.step) return null;
  return <LiveRegionBody key={found.index} step={found.step} />;
});

/// Expanded by default. The header button toggles the body; Ctrl/Cmd+L
/// collapses it like TUI `collapse_all_collapsible`, without touching
/// TranscriptView's own bubble-remount epoch. The body stays MOUNTED and is
/// hidden with `display: none`, so nested ToolContent open state survives a
/// collapse/expand round-trip.
function LiveRegionBody({ step }) {
  const [collapsed, setCollapsed] = useState(false);
  useEffect(() => {
    const onKey = (e) => {
      if (e.key === 'l' && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        setCollapsed(true);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  const list = (step && Array.isArray(step.calls)) ? step.calls : [];
  const failed = list.some((c) => c && c.isError);
  return (
    <div
      data-turn-live-region
      style={{
        marginTop: 8,
        padding: '10px 14px',
        border: '1px solid var(--oc-ai-border)',
        borderRadius: 10,
        background: 'var(--oc-ai-surface)',
      }}
    >
      <div style={{ fontFamily: MONO_VAR, fontSize: 12, marginBottom: 4 }}>
        <button
          type="button"
          data-turn-live-toggle
          aria-expanded={!collapsed}
          onClick={() => setCollapsed((value) => !value)}
          style={{
            padding: 0,
            border: 0,
            background: 'transparent',
            color: 'var(--oc-warning)',
            opacity: 0.65,
            fontFamily: MONO_VAR,
            fontSize: 12,
            cursor: 'pointer',
          }}
        >
          {collapsed ? '\u25B8 streaming' : '> streaming'}
        </button>
        {failed ? <Tag color="red" style={{ marginLeft: 8 }}>error</Tag> : null}
      </div>
      <div data-turn-live-body style={{ display: collapsed ? 'none' : undefined }}>
        <StepBody step={step} flatCalls />
      </div>
    </div>
  );
}

/// The newest steps turn that is still running its ladder (no Say yet,
/// `progressActive` true — falling back to the open-call test for older
/// hand-built turns), if any — or null the moment a Say starts streaming
/// (TUI chat_stream.rs: the Say's first chunk disarms `progress_active`, so
/// the region clears in the same frame the ladder retires). Mirrors
/// StepsContent's `ladderRunning` logic; kept beside it so the two can
/// never drift apart.
function findRunningStepsTurn(turns, sayStreaming) {
  if (!Array.isArray(turns) || sayStreaming) return null;
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    const turn = turns[i];
    if (!turn || turn.kind !== 'steps') continue;
    // null: closed by its Say, or not running — either way no live payload.
    if (settledSteps(turn, false) === null) return null;
    const steps = Array.isArray(turn.steps) ? turn.steps : [];
    const step = steps.length > 0 ? steps[steps.length - 1] : null;
    return step ? { index: i, step } : null;
  }
  return null;
}

/// Say header preview: imported from sayText.js and shared with the
/// body-side first-line dedup (transcript.jsx) — one concatenation basis for
/// both sides, so the header preview and the skipped body line can never
/// drift apart. `image:true` marker rows are presentation, NOT Say text (TUI
/// parity: Image blocks never close a turn) and never feed the preview; an
/// empty/whitespace Say leaves the preview empty (bare colon).

/// Turn row (L0): ONE ghost Collapse for the whole turn — default CLOSED,
/// so a collapsed steps bubble shows only this row — while the ladder runs
/// its current step additionally streams in the SEPARATE turn live area
/// below (see header comment). L0 is fully UNCONTROLLED: plain user toggles,
/// NOT an auto-managed policy. Two label modes:
///   * no Say yet: `❯ N Step(s)`; `running` while `progressActive` stays
///     true from reasoning/tool activity until Say begins (older hand-built
///     turns without that field fall back to the open-call test);
///   * the turn's own Say: `❯ N Steps: {first-line preview}` — the
///     running tag MOVES onto the Say row (driven by `sayActive`, the
///     sayStreaming ladder flag from the reducer) so the hint survives the
///     Say until the sub-turn's ladder really ends; `error` still shows once
///     running settles. Clicking the Say row drills the SAME Collapse.
/// Say text: only the first non-blank line (preview) rides in the label —
/// the full Say body renders outside, as this component's sibling (see the
/// header comment).
export const StepsContent = memo(function StepsContent({ turn, preview }) {
  const sayStreaming = useContext(SayStreamingContext);
  const steps = turn && Array.isArray(turn.steps) ? turn.steps : [];
  const calls = steps.flatMap((s) => ((s && Array.isArray(s.calls)) ? s.calls : []));
  // Same Say test bubbleItems.js uses for its progressActive freeze (image
  // markers count — they ride in the say segment like any non-step part);
  // the running flag and the settled-rows gate live in steps/ladder.js.
  const hasSay = turnHasSay(turn);
  const running = ladderTurnRunning(turn);
  // Ladder lifecycle (TUI chat_flatten.rs + chat_steps.rs::settled_steps):
  // while the sub-turn runs (no Say yet, progress armed) the LAST step is
  // IN FLIGHT — it streams only in the turn live region below and enters
  // the ladder once it settles; the first in-flight step therefore renders
  // ZERO ladder rows (the region is the turn's only surface). The moment a
  // Say starts streaming the whole ladder RETIRES with the region — the
  // transcript shows only the streaming Say — and returns on seal as
  // `N Steps: preview`. Pure render-time gating: disclosure state is
  // untouched (the Collapse below is uncontrolled).
  const settled = settledSteps(turn, sayStreaming);
  if (settled !== null && settled.length === 0) return null;
  const ladderRunning = settled !== null;
  const visibleSteps = settled || steps;
  // The TURN LIVE REGION rides the ladder's OWN pre-Say activity (TUI
  // parity: Say's first chunk settles the ladder even while the running tag
  // rides the Say row), so `sayActive` must NOT keep it alive — its running
  // scan lives in `findRunningStepsTurn` above, NOT in this bubble.
  // L0/L1/L2/L3 are ALL uncontrolled: folded by default, antd's own state
  // survives streaming rerenders, and Ctrl+L / ⤒ 收起 remounts the bubble
  // (epoch key in transcript.jsx) to reset. No auto effects, no overrides.
  const errored = calls.some((c) => c && c.isError);
  const headingPreview = preview ?? sayPresentation(turn.say, turn.sayActive === true).preview;
  const count = visibleSteps.length;
  const headerText = hasSay
    ? `Say(${count} step${count === 1 ? '' : 's'}):${headingPreview ? ' ' + headingPreview : ''}`
    : `${count} Step${count === 1 ? '' : 's'}`;
  const collapseClass = hasSay
    ? 'oc-tui-steps-collapse oc-tui-steps-collapse--say'
    : 'oc-tui-steps-collapse oc-tui-steps-collapse--steps';
  return (
    <>
      <Collapse
        className={collapseClass}
        expandIcon={disclosureIcon}
        size="small"
        ghost
        items={[{
          key: 'steps',
          label: (
            <span
              className={hasSay ? 'oc-tui-say-header' : 'oc-tui-steps-header'}
              style={{ fontFamily: MONO_VAR, fontSize: 13 }}
            >
              {headerText}
              {!running && hasSay && typeof turn.turnDurationMs === 'number' && turn.turnDurationMs >= 1000 ? (
                <span className="oc-tui-turn-dur"> · {formatRunDuration(turn.turnDurationMs)}</span>
              ) : null}
              {running ? (
                <span className="oc-tui-running" style={{ marginLeft: 12 }}>
                  <TuiSpinner />
                  <span>running</span>
                </span>
              ) : null}
              {!running && errored ? <Tag color="red" style={{ marginLeft: 12 }}>error</Tag> : null}
            </span>
          ),
          children: visibleSteps.map((step, i) => (
            <StepCollapse key={'step:' + (i + 1)} step={step} index={i} />
          )),
        }]}
      />
    </>
  );
});

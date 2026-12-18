// transcript.jsx — chat transcript on @ant-design/x Bubble.List (T3
// migration of render.jsx). Reduced assistant segments that contain a step
// ladder become one visual Turn bubble:
//   user   → placement end,   variant filled   (user avatar, monospace body)
//   ai     → placement start, variant outlined (robot avatar, monospace body)
//   think  → placement start, variant borderless, ghost 💭 Thinking collapse
//            (standalone turns — pure-text rounds; a tool round's thinking
//            lives INSIDE its step, see below)
//   assistantTurn → placement start, outlined Turn containing collapsed
//            `❯ N Steps [running|error]` + visible Say. Opening the Turn
//            reveals Step rows; opening a Step reveals Thinking + an
//            N-function-calls aggregate; opening it reveals calls, and an
//            individual call reveals its result.
//   tool   → placement start, variant borderless, 🔧 collapse with
//            duration + error tag + input/output paragraphs (flat rows now
//            only for `task` — the subagent handle; renderer lives in
//            stepsBlock.jsx alongside the ladder)
//   sys    → placement start, variant borderless, centered secondary text
//   compaction → placement start, variant borderless, 📝 Compaction ghost
//            collapse (default closed, `📝 Compaction (N lines)` header; the
//            summary body in the mono streaming-Say style) — TUI
//            compaction_block.rs parity
//   subagent → placement start, variant borderless, 🤖 fold block with
//            status tag + child replay drill-in (subagentBlock.jsx); its
//            header shows the shared disclosure glyph (❯ / ▸) and ALL
//            subagent blocks of the transcript open / close together.
//            Every 🤖 block (standalone bubble or absorbed part) is keyed
//            by its tool-call id (bubbleItems.js subagentKey), so a done
//            rebuild that re-folds the list never remounts an open block
//            and its drill-in modal stays bound to the same subagent
// Assistant Say stays visible at the Turn level — never folded into Steps.
// Collapse-all: Ctrl/Cmd+L (window keydown) or the `⤒ 收起` link bumps an
// epoch key on Bubble.List, remounting every bubble so the uncontrolled
// Collapses (step rows, call rows) reset closed, and closes the subagent
// disclosure at the same time. That disclosure is ONE transcript-wide
// `{ open, toggle }` (subagentFold.js, TUI toggle_subagents parity) held
// here — not inside the remounted bubbles — and handed to every subagent
// block through SubagentFoldContext: any subagent header toggles all of
// them; the default is closed (▸).
// Cancel pass-through: chat.jsx hands `sessionId` + `onNotice` and the view
// wraps its content in SubagentCancelContext (subagentBlock.jsx) so a running
// 🤖 block can show its `[✕ cancel]` link; every other caller passes neither,
// the provider carries null and no link renders anywhere (drill-in child
// view, execution replays).
// UsageFooter / StatusTag (moved from render.jsx verbatim in spirit) stay
// below the list; the empty-state hint keeps the old wording contract.

import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import { Bubble } from '@ant-design/x';
import { Collapse, Empty, Tag, Typography } from 'antd';
import { isEmptyTranscript, itemsFromTurns, subagentKey, usageLine } from './bubbleItems.js';
import { disclosureIcon, SayStreamingContext, sayStreamingOf, StepsContent, StreamingSay, ThinkContent, ToolContent, TurnLiveRegion } from './stepsBlock.jsx';
import { compactionHeader } from './transcript/compaction.js';
import { sayPresentation } from './transcript/markdown.js';
import { AssistantText, TextRows } from './transcript/text.jsx';
import { Markdown } from './project/markdown.jsx';
import { CopyButton } from './ui/copyButton.jsx';
import { SubagentCancelContext, SubagentContent } from './subagentBlock.jsx';
import { BgOpenContext, BgShellBlock, BgShellFoldGroup } from './bgShellBlock.jsx';
import { SubagentFoldContext } from './subagentFold.js';
import { MONO_VAR } from './ui/mono.js';
import { safeImageSrc } from './ui/imageSrc.js';
import { ImageLightbox } from './ui/imageLightbox.jsx';
import './transcript/transcriptMobile.css';

const { Text, Paragraph } = Typography;


/// user / ai body: same monospace pre-wrap paragraph the old TextTurn used
/// (message roles are identified by the user / robot avatars).
function TranscriptImage({ src }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <img
        className="oc-chat-image"
        src={src}
        alt="[image]"
        style={{ cursor: 'zoom-in' }}
        onClick={() => setOpen(true)}
      />
      <ImageLightbox open={open} src={src} alt="对话图片" onClose={() => setOpen(false)} />
    </>
  );
}

function TextContent({ turn, hideHeader = false }) {
  if (turn.role === 'assistant' && !turn.image) return <AssistantText turn={turn} hideHeader={hideHeader} />;
  const imageSrc = turn.image ? safeImageSrc(turn.url) : null;
  if (imageSrc) {
    return <TranscriptImage src={imageSrc} />;
  }
  const isUser = turn.role === 'user';
  return (
    <div className={isUser ? 'oc-tui-user-block' : undefined}>
      {isUser ? (
        <div className="oc-tui-user-header" style={{ fontFamily: MONO_VAR }}>{'❯ User:'}</div>
      ) : null}
      <Paragraph
        className={isUser ? 'oc-tui-user-body' : undefined}
        style={{
          fontFamily: MONO_VAR,
          fontSize: 13,
          whiteSpace: 'pre-wrap',
          wordBreak: 'break-word',
          marginBottom: 0,
        }}
      >
        {turn.text || ''}
      </Paragraph>
    </div>
  );
}

/// One visual assistant Turn. `itemsFromTurns` merges all adjacent step
/// segments into one ladder and keeps the closing Say as visible speech —
/// the run ends at its Say, so a ladder streamed after it renders as its own
/// Turn. The resulting top-level shape is always one `N Steps` summary plus
/// Say. The WHOLE content (including the Say segment, sayActive and
/// progressActive) travels into StepsContent: the Say header reads its
/// single-line preview and the Say-row running tag from it, while the Say
/// BODY still renders below as sibling nodes.
///
/// Subagent blocks absorbed between the ladder and its Say (`itemsFromTurns`)
/// render ABOVE the pair's header row: the section never cuts through the
/// Say — header row and Say body stay contiguous — the same order the TUI
/// flattens (`chat_steps.rs::render_order` hoists the section above the
/// pair); parts from the first Say text on keep their place below the body.
const AssistantTurnContent = memo(function AssistantTurnContent({ turn }) {
  const say = turn && Array.isArray(turn.say) ? turn.say : [];
  // Streaming keeps the compact raw preview. Completed answers render the
  // complete Markdown document below the ladder; no line is stripped from
  // a heading, list, code fence or table, and no preview duplicates the body.
  const presentation = useMemo(() => {
    if (turn.sayActive === true) return sayPresentation(say, true);
    const isText = (part) => part.kind === 'text' && !part.image;
    return { preview: '', rows: [], markdown: say.filter(isText).map((part) => part.text || '').join(''), other: say.filter((part) => !isText(part)) };
  }, [say, turn.sayActive]);
  // The lead ends at the FIRST text part, empty or not: the TUI opens its
  // Say block on the first delta of any content (chat_stream.rs), so a
  // whitespace-only first chunk already hoists the section there. Without
  // a text part at all (`[subagent]`, Say not started) nothing hoists —
  // the TUI has no Say block to pair with either, so the order matches in
  // every window and does not move when the text turns non-empty.
  const firstSay = say.findIndex((part) => (
    part && part.kind === 'text' && !part.image && typeof part.text === 'string'
  ));
  const lead = firstSay < 0 ? [] : say.slice(0, firstSay).filter((part) => part && (part.kind === 'subagent' || part.kind === 'bg_shell'));
  const body = presentation.other.filter((part) => !lead.includes(part));
  return (
    <div>
      {/* The subagent/bg_shell section sits ABOVE the pair (never inside the Say):
          header row and Say body stay contiguous, like the TUI. */}
      {lead.map((part, index) => (
        <div key={part.kind === 'bg_shell' ? ('bg:' + (part.id || index)) : subagentKey(part, index)} style={{ marginBottom: 8 }}>
          {part.kind === 'bg_shell' ? <BgShellBlock turn={part} /> : <SubagentContent turn={part} />}
        </div>
      ))}
      <StepsContent turn={turn} preview={presentation.preview} />
      {body.length > 0 || presentation.rows.length > 0 || presentation.markdown ? (
        // TUI Step+Say flow: indented Markdown body directly below `▸ Say(n steps):`.
        <div className="oc-tui-say-body oc-assistant-say">
          {presentation.markdown && (
            <>
              <Markdown text={presentation.markdown} />
              {presentation.markdown.trim() ? (
                <div className="oc-msg-actions">
                  <CopyButton text={presentation.markdown} ariaLabel="复制消息" className="oc-msg-copy-btn" />
                </div>
              ) : null}
            </>
          )}
          {!!presentation.rows.length && <TextRows rows={presentation.rows} />}
          {body.map((part, index) => {
            if (part.kind === 'think') {
              return <ThinkContent key={'think:' + index} turn={part} />;
            }
            if (part.kind === 'subagent') {
              return <SubagentContent key={subagentKey(part, index)} turn={part} />;
            }
            if (part.kind === 'bg_shell') {
              return <BgShellBlock key={'bg:' + (part.id || index)} turn={part} />;
            }
            if (part.kind === 'sys') {
              // Absorbed retry/status row (bubbleItems): render as the centered
              // sys line inside the bubble tail, not as an AI text part.
              return <SysContent key={'sys:' + index} turn={part} />;
            }
            return (
              <div key={'say:' + index} style={index === 0 ? undefined : { marginTop: 8 }}>
                <TextContent turn={part} hideHeader />
              </div>
            );
          })}
        </div>
      ) : null}
    </div>
  );
});

/// Reasoning and tool rows live in stepsBlock.jsx (ThinkContent /
/// ToolContent, moved there verbatim when the step ladder landed) — the
/// think/tool/steps bubbles below all render through them.

/// System status lines: centered, secondary, small.
function SysContent({ turn }) {
  return (
    <div style={{ textAlign: 'center', width: '100%' }}>
      <Text type="secondary" style={{ fontSize: 12 }}>{turn.text}</Text>
    </div>
  );
}

/// 📝 Compaction block (TUI compaction_block.rs::render_collapsible parity):
/// ONE ghost Collapse — closed, the header is `📝 Compaction (N lines)`
/// (the count of hidden summary lines); open, `📝 Compaction` with every
/// line in the mono 12px pre-wrap body (the StreamingSay text style). The
/// disclosure is the user's own local state: default CLOSED, except a
/// still-streaming block (`streaming: true`, the compaction_delta fold)
/// which opens by default so the summary is visible while the summarizing
/// call runs, and keeps the user's state through the finalize rerender
/// (TUI finalize_compaction preserves it). Ctrl/Cmd+L remounts the bubble
/// (epoch key above) and resets it closed like every other level.
function CompactionContent({ turn }) {
  const text = turn && typeof turn.text === 'string' ? turn.text : '';
  const [open, setOpen] = useState(turn && turn.streaming === true);
  return (
    <div data-compaction-block style={{ marginTop: 8 }}>
      <Collapse
        expandIcon={disclosureIcon}
        size="small"
        ghost
        activeKey={open ? ['compaction'] : []}
        onChange={() => setOpen((value) => !value)}
        items={[{
          key: 'compaction',
          label: <span style={{ fontFamily: MONO_VAR, fontSize: 12 }}>{compactionHeader(text, open)}</span>,
          children: (
            <div
              data-compaction-body
              style={{
                fontFamily: MONO_VAR,
                fontSize: 12,
                whiteSpace: 'pre-wrap',
                color: 'var(--oc-text-tertiary)',
              }}
            >
              {text}
            </div>
          ),
        }]}
      />
    </div>
  );
}

/// Per-role Bubble config. Keys beyond the built-in ai/system/user are X's
/// documented extension point (RoleType = Record<AnyStr, RoleProps>).
const BUBBLE_ROLES = {
  user: {
    placement: 'end',
    variant: 'filled',
    contentRender: (content) => <TextContent turn={content} />,
  },
  ai: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <TextContent turn={content} />,
  },
  assistantTurn: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <AssistantTurnContent turn={content} />,
  },
  // Defensive/history only: since reasoning_delta streams straight into the
  // steps ladder (reduce.js appendThinkDelta), the live path no longer
  // produces `think` turns — this role only renders turns built by older
  // reducers / hand-built fixtures.
  think: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <ThinkContent turn={content} />,
  },
  // Defensive standalone step ladder. Normal steps+Say runs are grouped by
  // itemsFromTurns into assistantTurn above; this only fires for turns the
  // grouping walk cannot attach (e.g. non-assistant role).
  steps: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <StepsContent turn={content} />,
  },
  tool: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <ToolContent turn={content} />,
  },
  sys: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-sys',
    contentRender: (content) => <SysContent turn={content} />,
  },
  // 📝 Compaction summary block: its own model-surface card (itemsFromTurns
  // never absorbs it into an assistant run) at the summary message's
  // persisted position — the head of the folded transcript.
  compaction: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <CompactionContent turn={content} />,
  },
  // Subagent fold block: header + status + drill-in replay live in
  // subagentBlock.jsx; shares the model-output card surface for consistency.
  // Its ❯ / ▸ disclosure is the ONE transcript-wide flag (SubagentFoldContext
  // above), so every subagent block of this list opens / closes together.
  subagent: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <SubagentContent turn={content} />,
  },
  bgShell: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <BgShellBlock turn={content} />,
  },
  bgShellFold: {
    placement: 'start',
    variant: 'borderless',
    className: 'oc-bubble-model',
    contentRender: (content) => <BgShellFoldGroup turn={content} />,
  },
};

/// Footer chip: ▲in / ▼out / Σ total (+ context % only when a frame carried a
/// context-window figure — llm_usage payloads have none today, see report).
export function UsageFooter({ usage }) {
  if (!usage) {
    return null;
  }
  return (
    <div style={{ marginTop: 12, fontFamily: MONO_VAR, fontSize: 12 }}>
      <Text type="secondary">{usageLine(usage)}</Text>
    </div>
  );
}

export function StatusTag({ status, error }) {
  if (status === 'done') {
    return <Tag color="green" style={{ marginTop: 8 }}>done</Tag>;
  }
  if (status === 'error') {
    return <Tag color="red" style={{ marginTop: 8 }}>{'error: ' + (error || 'error')}</Tag>;
  }
  return null;
}

/// Empty-state hint: the console-wide antd Empty idiom (same as
/// project/projectsTab.jsx). antd's Empty already carries marginBlock: 32, so the
/// old outer 48px padding was double breathing room (~230px total). We drop
/// the wrapper div and pin the Empty's own margin to 24 — the vertical space
/// is now ONE spacing decision, not two stacked ones. `text` still lands in
/// the DOM as the Empty description.
export function EmptyHint({ text }) {
  return <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={text} style={{ marginBlock: 24 }} />;
}

export const TranscriptView = memo(function TranscriptView({
  turns, usage, status, error, emptyText, active = true, autoScroll = true,
  sayStreaming = false, sessionId, onNotice, onOpenBg, showUsageFooter = true,
}) {
  const empty = isEmptyTranscript(turns, showUsageFooter ? usage : null);
  // Collapse-all epoch: Ctrl/Cmd+L (or the ⤒ link) bumps the key on
  // Bubble.List, remounting every bubble so the uncontrolled Collapses
  // reset closed — step rows and call rows alike. Say bubbles remount
  // too but hold no local state, so nothing visually changes for them.
  const [epoch, setEpoch] = useState(0);
  // The subagent disclosure is NOT bubble-local: one transcript-wide flag
  // (default closed) drives every subagent block's ❯ / ▸ glyph and body,
  // toggled from any subagent header (TUI toggle_subagents). It lives here
  // because the bubbles remount on collapse-all — so that path must close
  // it explicitly, next to the epoch bump.
  const [subagentsOpen, setSubagentsOpen] = useState(false);
  const collapseAll = useCallback(() => {
    setEpoch((e) => e + 1);
    setSubagentsOpen(false);
  }, []);
  useEffect(() => {
    if (!active) return undefined;
    const onKey = (e) => {
      if (e.key === 'l' && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        collapseAll();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [collapseAll, active]);
  const fold = useMemo(() => ({ open: subagentsOpen, toggle: () => setSubagentsOpen((v) => !v) }), [subagentsOpen]);
  const cancelCtx = useMemo(() => (sessionId ? { sessionId, onNotice } : null), [sessionId, onNotice]);
  const bubbleItems = useMemo(() => itemsFromTurns(turns, sayStreaming), [turns, sayStreaming]);
  // Cancel context pass-through (header): null without a session → no link.
  return (
    <SubagentCancelContext.Provider value={cancelCtx}>
      <div className="oc-transcript-root">
        {empty ? (
          <EmptyHint text={emptyText || '暂无消息'} />
        ) : (
          <>
            <div style={{ textAlign: 'right' }}>
              <Typography.Link
                className="oc-transcript-collapse-all"
                onClick={collapseAll}
                type="secondary"
                style={{ fontFamily: MONO_VAR, fontSize: 12 }}
              >
                ⤒ 收起
              </Typography.Link>
            </div>
            <BgOpenContext.Provider value={onOpenBg || null}>
              <SubagentFoldContext.Provider value={fold}>
                {/* `sayStreaming` (a Say is streaming below the list): every
                    running ladder retires with the live region until the Say
                    seals — TUI chat_flatten.rs parity. A ladder left with zero
                    rows drops its (empty) bubble too (itemsFromTurns). */}
                <SayStreamingContext.Provider value={sayStreaming === true}>
                  <Bubble.List key={epoch} items={bubbleItems} role={BUBBLE_ROLES} autoScroll={autoScroll} />
                </SayStreamingContext.Provider>
              </SubagentFoldContext.Provider>
            </BgOpenContext.Provider>
          </>
        )}
        {showUsageFooter ? <UsageFooter usage={usage} /> : null}
        <StatusTag status={status} error={error} />
      </div>
    </SubagentCancelContext.Provider>
  );
});

/// The console transcript FLOW shared by the execution replays (fleet detail,
/// DAG agent step) and shaped exactly like chat.jsx's scroll container: the
/// message list, then the STREAMING Say (raw pendingSay, no marker), then the
/// TURN LIVE REGION — the same reducer as chat, so the same live surfaces
/// (TUI parity: both ride the transcript scroll, never inside a bubble).
export function LiveTranscriptFlow({ turns, pendingSay = '', usage, status, error, emptyText }) {
  const sayStreaming = sayStreamingOf(pendingSay);
  return (
    <>
      <TranscriptView
        turns={turns}
        usage={usage}
        status={status}
        error={error}
        emptyText={emptyText}
        sayStreaming={sayStreaming}
      />
      <StreamingSay text={pendingSay} />
      <TurnLiveRegion turns={turns} sayStreaming={sayStreaming} />
    </>
  );
}

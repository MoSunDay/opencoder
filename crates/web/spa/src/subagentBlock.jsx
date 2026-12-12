// subagentBlock.jsx — render for `subagent` turns (reduce.js folds
// subagent_start / subagent_child / subagent_end into one turn of kind
// 'subagent' carrying the child's already-reduced `events`). TUI chat.rs
// parity: one collapsible block per subagent — the body is the COMPACT line
// list (childLines → CompactLines: one row per child event, the block stays
// light) — plus the `[→ view]` drill-in that opens the full child-session
// view (subagentView.jsx: the console TranscriptView over the child's turns,
// replayed from /events after=0 when the block carries no live events). This
// file owns only the `viewing` flag; the modal, the replay stream and the
// reset-rebuild contract live in subagentView.jsx. The disclosure state comes
// from subagentFold.js (useSubagentFold): every block shares ONE
// transcript-wide `open` flag, so any subagent header toggles all of them
// (TUI toggle_subagents); the header glyph is the ladder's own ❯ / ▸
// (disclosureIcon, stepsBlock.jsx). No props drilled in from chat state.
// Every 🤖 block is keyed by its tool-call id (bubbleItems.js subagentKey),
// so the block-local `viewing` flag survives the done rebuild of the list.
// Cancel (TUI subagent_cancel.rs parity): a RUNNING block inside a transcript
// that knows its session (TranscriptView's SubagentCancelContext — chat.jsx
// passes {sessionId, onNotice}; the drill-in child view and every other
// TranscriptView caller pass none, so they never show the link) renders a
// `[✕ cancel]` link: two clicks inside subagentCancel.js's window POST
// /api/sessions/:id/subagents/:task_id/cancel (api_subagents.rs); the arm is
// the label's own transient state, the link hides while the request flies
// and stays hidden once fired (the live subagent_end{cancelled} frame flips
// the status); a 404/409 (already finished / not running) brings it back
// with an error notice.

import { Collapse, Tag, Typography } from 'antd';
import { createContext, useContext, useEffect, useState } from 'react';
import { apiPost } from './api.js';
import { err } from './notice.js';
import { armTimeLeft, nextCancelClick } from './subagentCancel.js';
import { disclosureIcon } from './stepsBlock.jsx';
import { SubagentViewModal } from './subagentView.jsx';
import { compactionHeader } from './transcript/compaction.js';
import { useSubagentFold } from './subagentFold.js';
import { MONO_VAR } from './ui/mono.js';
import { statusColor } from './ui/statusTag.jsx';

const { Text, Paragraph } = Typography;

/// What a transcript hands its 🤖 blocks for the cancel link: `{ sessionId,
/// onNotice }` from the owning chat, or null (no session → no link anywhere,
/// e.g. the drill-in child view and the execution replays).
export const SubagentCancelContext = createContext(null);

/// The subagent turn statuses the shared console table (ui/statusTag.jsx)
/// covers. Everything outside these four keeps the historical `processing`
/// blue: a subagent mid-flight (or carrying a status this block does not
/// know) must read as live, not as neutral/grey.
const SUBAGENT_STATUSES = ['running', 'done', 'error', 'cancelled'];

/// antd Tag color per subagent turn status — a thin delegation to the
/// console-wide statusColor table, with the `processing` fallback above.
export function statusColorOf(status) {
  return SUBAGENT_STATUSES.includes(status) ? statusColor(status) : 'processing';
}

/// Child usage → 'Σ n tokens', or null when the run emitted no llm_usage.
export function usageTextOf(usage) {
  const u = usage || {};
  return Number.isFinite(u.total) && u.total !== null ? 'Σ ' + u.total + ' tokens' : null;
}

/// Longest summary the header (and the event-less body) prints, ellipsis
/// included. A restored block carries the record's FULL result text
/// (task_result readback, reduce/snapshot.js subagentTurnOf) — the header
/// line shows its head only; the drill-in view has the whole transcript.
export const SUMMARY_MAX = 120;

/// Summary text for the header and the event-less body: whitespace collapsed
/// to one line, capped at SUMMARY_MAX characters with an ellipsis once it
/// had to be cut; '' for a missing / blank summary.
export function summaryTextOf(summary) {
  const text = typeof summary === 'string' ? summary.replace(/\s+/g, ' ').trim() : '';
  return text.length > SUMMARY_MAX ? text.slice(0, SUMMARY_MAX - 1).trimEnd() + '…' : text;
}

/// A subagent turn ({events, usage}) → compact line descriptors for the
/// collapsed block body (the drill-in view renders the same turn shapes as
/// a full transcript through TranscriptView instead, subagentView.jsx).
/// `steps` events (the child's step ladder) flatten to ONE line per call —
/// the child's step thinking is intentionally not listed at this density.
export function childLines(turn) {
  const t = turn || {};
  const list = Array.isArray(t.events) ? t.events : [];
  const lines = [];
  list.forEach((ev, i) => {
    const kind = (ev && ev.kind) || 'text';
    if (kind === 'steps') {
      let j = 0;
      for (const step of (ev && ev.steps) || []) {
        for (const call of (step && step.calls) || []) {
          lines.push({ key: 'tool:' + i + ':' + j, kind: 'tool', text: call.name || 'tool', isError: !!call.isError });
          j += 1;
        }
      }
      return;
    }
    if (kind === 'tool') {
      lines.push({ key: 'tool:' + i, kind: 'tool', text: (ev && ev.name) || 'tool', isError: !!(ev && ev.isError) });
      return;
    }
    if (kind === 'think') {
      lines.push({ key: 'think:' + i, kind: 'think', text: (ev && ev.text) || '' });
      return;
    }
    if (kind === 'sys') {
      lines.push({ key: 'sys:' + i, kind: 'sys', text: (ev && ev.text) || '' });
      return;
    }
    if (kind === 'compaction') {
      // Compacted density: the 📝 block is ONE closed header line (the
      // summary body is the parent transcript's drill-down, not this list's).
      lines.push({ key: 'compaction:' + i, kind: 'compaction', text: compactionHeader((ev && ev.text) || '', false) });
      return;
    }
    lines.push({ key: 'text:' + i, kind: 'text', text: (ev && ev.text) || '' });
  });
  const usage = usageTextOf(t.usage);
  if (usage) {
    lines.push({ key: 'usage', kind: 'usage', text: usage });
  }
  return lines;
}

function LineRow({ line }) {
  if (line.kind === 'tool') {
    return (
      <div style={{ fontFamily: MONO_VAR, fontSize: 12, padding: '1px 0' }}>
        🔧 {line.text}
        {line.isError ? <Tag color="red" style={{ marginLeft: 8 }}>error</Tag> : null}
      </div>
    );
  }
  if (line.kind === 'think') {
    return <Paragraph style={{ fontStyle: 'italic', color: 'var(--oc-text-tertiary)', fontSize: 12, whiteSpace: 'pre-wrap', marginBottom: 0 }}>{line.text}</Paragraph>;
  }
  if (line.kind === 'sys' || line.kind === 'usage' || line.kind === 'compaction') {
    return <Text type="secondary" style={{ fontSize: 12 }}>{line.text}</Text>;
  }
  return (
    <Paragraph style={{ fontFamily: MONO_VAR, fontSize: 12, whiteSpace: 'pre-wrap', wordBreak: 'break-word', margin: 0 }}>
      {line.text}
    </Paragraph>
  );
}

export function CompactLines({ lines }) {
  return (
    <div>
      {(lines || []).map((line) => <LineRow key={line.key} line={line} />)}
    </div>
  );
}

/// Expanded body: the compact child lines. A block with no folded child
/// EVENTS (restored from a snapshot — child frames only reach the drill-in
/// replay) keeps its summary in view plus the drill-in hint instead of an
/// empty pane: the open header hides the summary, so it would vanish
/// entirely. With the drill-in available the body stays compact (the capped
/// summary defers to the view); without a child session it prints the full
/// text. A lone usage line (spend reported, nothing else folded) stays below.
function SubagentBody({ turn, lines, onView }) {
  const t = turn || {};
  const full = typeof t.summary === 'string' ? t.summary.trim() : '';
  const drillIn = !!t.childSessionId;
  if (lines.some((line) => line.kind !== 'usage') || (!full && !drillIn)) {
    return <CompactLines lines={lines} />;
  }
  const text = drillIn ? summaryTextOf(full) : full;
  return (
    <div>
      {text ? <Paragraph style={{ fontSize: 12, whiteSpace: 'pre-wrap', marginBottom: 4 }}>{text}</Paragraph> : null}
      {drillIn ? (
        <Typography.Link style={{ fontFamily: MONO_VAR, fontSize: 12 }} onClick={() => onView()}>
          [→ view]
        </Typography.Link>
      ) : null}
      {lines.length > 0 ? <div style={{ marginTop: 4 }}><CompactLines lines={lines} /></div> : null}
    </div>
  );
}

/// `[✕ cancel]` on a running block: two-click confirm (subagentCancel.js).
/// `arm` is the transient armed state (`[✕ again?]`); `cancelling` hides the
/// link from the firing click on — a fired cancel (either fired:true or the
/// stale-row fired:false) never brings it back, the live subagent_end
/// {cancelled} frame flips the status instead; only a refusal (404 unknown /
/// already finished, 409 not running) or a network failure restores it with
/// an error notice. The arm lapses with its window, so `[✕ again?]` never
/// outlives the window it advertises.
function SubagentCancelLink({ turn, sessionId, onNotice }) {
  const [arm, setArm] = useState(null);
  const [cancelling, setCancelling] = useState(false);
  useEffect(() => {
    if (!arm) return undefined;
    const timer = setTimeout(() => setArm((a) => (a === arm ? null : a)), armTimeLeft(arm, Date.now()));
    return () => clearTimeout(timer);
  }, [arm]);
  const onCancelClick = async (e) => {
    e.stopPropagation(); // arm / fire without toggling the collapse
    const { arm: nextArm, fire } = nextCancelClick(arm, turn.id, Date.now());
    setArm(nextArm);
    if (!fire || cancelling) return;
    setCancelling(true);
    try {
      await apiPost('/api/sessions/' + encodeURIComponent(sessionId) + '/subagents/' + encodeURIComponent(turn.id) + '/cancel');
      // Fired (or already finished): keep the link hidden — the status flip
      // lands through the stream.
    } catch {
      setCancelling(false);
      setArm(null);
      if (onNotice) onNotice(err('subagent 已结束或已取消'));
    }
  };
  if (cancelling) {
    return <Text type="secondary" style={{ marginLeft: 8 }}>cancelling…</Text>;
  }
  return (
    <Typography.Link style={{ marginLeft: 8 }} onClick={onCancelClick}>
      [{arm ? '✕ again?' : '✕ cancel'}]
    </Typography.Link>
  );
}

function SubagentLabel({ turn, open, onView }) {
  const status = (turn && turn.status) || 'running';
  const summary = open ? '' : summaryTextOf(turn && turn.summary);
  // The cancel link exists only for a LIVE block of a known task id inside a
  // transcript that owns a session (context value); SubagentContent reads
  // nothing new — the label reads the context directly.
  const cancelCtx = useContext(SubagentCancelContext);
  const cancelable = !!(status === 'running' && turn && turn.id && cancelCtx && cancelCtx.sessionId);
  return (
    <span style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
      🤖 {(turn && turn.name) || 'subagent'} · {status}
      <Tag color={statusColorOf(status)} style={{ marginLeft: 8 }}>{status}</Tag>
      {summary ? <Text type="secondary">{summary}</Text> : null}
      {cancelable ? (
        <SubagentCancelLink turn={turn} sessionId={cancelCtx.sessionId} onNotice={cancelCtx.onNotice} />
      ) : null}
      {turn && turn.childSessionId ? (
        <Typography.Link
          style={{ marginLeft: 8 }}
          onClick={(e) => {
            e.stopPropagation(); // drill in without toggling the collapse
            onView();
          }}
        >
          [→ view]
        </Typography.Link>
      ) : null}
    </span>
  );
}

export function SubagentContent({ turn }) {
  // Transcript-wide disclosure (subagentFold.js): `open` drives this block's
  // glyph AND body, `toggle` flips every subagent block of the transcript.
  const { open, toggle } = useSubagentFold();
  const cancelCtx = useContext(SubagentCancelContext);
  // The drill-in flag is block-local: the view itself (replay stream, reset
  // rebuild) lives in subagentView.jsx.
  const [viewing, setViewing] = useState(false);
  const lines = childLines({ events: (turn && turn.events) || [], usage: turn && turn.usage });
  const openView = () => setViewing(true);
  return (
    <div>
      <Collapse
        size="small"
        expandIcon={disclosureIcon}
        activeKey={open ? ['sa'] : []}
        // antd's keys argument is ignored on purpose: the state is the
        // transcript-wide flag, so a click anywhere on this header means
        // "flip all subagent blocks" ([→ view] stops propagation above).
        onChange={() => toggle()}
        items={[{
          key: 'sa',
          label: <SubagentLabel turn={turn} open={open} onView={openView} />,
          children: <SubagentBody turn={turn} lines={lines} onView={openView} />,
        }]}
      />
      <SubagentViewModal turn={turn} open={viewing} sessionId={cancelCtx?.sessionId} onNotice={cancelCtx?.onNotice} onClose={() => setViewing(false)} />
    </div>
  );
}

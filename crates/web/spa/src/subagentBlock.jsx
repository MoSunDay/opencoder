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

import { Collapse, Tag, Typography } from 'antd';
import { useState } from 'react';
import { disclosureIcon } from './stepsBlock.jsx';
import { SubagentViewModal } from './subagentView.jsx';
import { compactionHeader } from './transcript/compaction.js';
import { useSubagentFold } from './subagentFold.js';
import { MONO_VAR } from './ui/mono.js';
import { statusColor } from './ui/statusTag.jsx';

const { Text, Paragraph } = Typography;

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

function SubagentLabel({ turn, open, onView }) {
  const status = (turn && turn.status) || 'running';
  const showSummary = !open && turn && typeof turn.summary === 'string' && turn.summary;
  return (
    <span style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
      🤖 {(turn && turn.name) || 'subagent'} · {status}
      <Tag color={statusColorOf(status)} style={{ marginLeft: 8 }}>{status}</Tag>
      {showSummary ? <Text type="secondary">{turn.summary}</Text> : null}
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
  // The drill-in flag is block-local: the view itself (replay stream, reset
  // rebuild) lives in subagentView.jsx.
  const [viewing, setViewing] = useState(false);
  const lines = childLines({ events: (turn && turn.events) || [], usage: turn && turn.usage });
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
          label: <SubagentLabel turn={turn} open={open} onView={() => setViewing(true)} />,
          children: <CompactLines lines={lines} />,
        }]}
      />
      <SubagentViewModal turn={turn} open={viewing} onClose={() => setViewing(false)} />
    </div>
  );
}

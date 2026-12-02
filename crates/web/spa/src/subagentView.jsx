// subagentView.jsx — the subagent drill-in VIEW (TUI chat.rs drill-in
// parity). `[→ view]` on a 🤖 block opens a full-width modal that shows the
// child session as a REAL sub-transcript: the console TranscriptView
// (markdown Says, tool input/output, step ladders, 📝 compaction) — never
// the compact line list the fold body uses (CompactLines, subagentBlock.jsx).
// Two data sources, in priority order:
//   1. `turn.events` non-empty — the parent stream already folds the child's
//      frames into the block (reduce.js `subagent_child` runs the SAME
//      reduceFrame on the nested event), so those already-reduced turns
//      render directly, with the turn's usage and pendingSay. No second
//      stream is opened for them.
//   2. else — a restored block after a reload (turnsFromMessages rebuilds it
//      with `events: []`, reduce/snapshot.js) or a child whose first frame
//      has not landed yet — replay the child session read-only from /events
//      after=0 (same authenticated stream as the main console, folded by the
//      same reduceFrame). The child's own `transcript_reset` (compaction)
//      rebuilds the replay from the child session's store snapshot through
//      snapshotTurns — `[Compaction, tail, continued run]`, one 📝 block at
//      the head, the pre-compaction history folded away like the parent (TUI
//      session_ui/reset_fold.rs) — then keeps folding the live frames. As
//      soon as source 1 has events the replay is aborted and it takes over.
// The stream effect starts on `open && childSessionId` and aborts on close /
// unmount (the ✕, the ← back link and the unmount path share the cleanup).
// Nothing is drilled in from chat state: the block (subagentBlock.jsx) owns
// only its `viewing` flag and hands the turn down.

import { Modal, Tag, Typography } from 'antd';
import { useEffect, useRef, useState } from 'react';
import { apiGet } from './api.js';
import { emptyStream, reduceFrame, snapshotTurns } from './reduce.js';
import { openStream } from './sse.js';
import { statusColorOf } from './subagentBlock.jsx';
import { LiveTranscriptFlow } from './transcript.jsx';
import { MONO_VAR } from './ui/mono.js';

/// Block status → the console StatusTag status of the embedded transcript's
/// footer (transcript.jsx StatusTag knows done / error / streaming only).
/// `cancelled` has no console tag: the title already carries the block's
/// own status tag.
function consoleStatusOf(status) {
  if (status === 'running') {
    return 'streaming';
  }
  return status === 'done' || status === 'error' ? status : null;
}

export function SubagentViewModal({ turn, open, onClose }) {
  const t = turn || {};
  const childSessionId = t.childSessionId || null;
  // Source 1 wins as soon as the parent stream folded anything into the
  // block; `hasLive` (not the array identity) keys the effect so a growing
  // events list never restarts it.
  const hasLive = Array.isArray(t.events) && t.events.length > 0;
  const [replay, setReplay] = useState(emptyStream);
  const streamRef = useRef(null);

  // Drill-in replay (source 2): open on modal mount, abort on close (the
  // effect cleanup covers the ✕, ← back and the unmount path alike).
  useEffect(() => {
    if (!open || !childSessionId || hasLive) {
      return undefined;
    }
    let closed = false;
    setReplay(emptyStream());
    streamRef.current = openStream({
      path: '/api/sessions/' + encodeURIComponent(childSessionId) + '/events',
      sessionId: childSessionId,
      after: 0,
      onFrame: (f) => {
        setReplay((s) => reduceFrame(s, f, Date.now()));
        // The wire payload is {} (runner/event.rs): only the child's store
        // snapshot knows the folded transcript. Best-effort: a failed read
        // keeps the streamed turns; a read landing after the modal closed
        // (or after source 1 took over) is dropped. Live frames after it
        // keep folding on top.
        if (!f || f.event !== 'transcript_reset') {
          return;
        }
        apiGet('/api/sessions/' + encodeURIComponent(childSessionId))
          .then((j) => {
            if (closed) {
              return;
            }
            const snapshot = snapshotTurns((j && j.messages) || [], j && j.meta);
            setReplay((s) => ({ ...s, turns: snapshot.turns }));
          })
          .catch(() => {});
      },
    });
    return () => {
      closed = true;
      if (streamRef.current) {
        streamRef.current.abort();
        streamRef.current = null;
      }
    };
  }, [open, childSessionId, hasLive]);

  const name = t.name || 'subagent';
  const status = t.status || 'running';
  const flow = hasLive
    ? {
      turns: t.events,
      pendingSay: t.pendingSay || '',
      usage: t.usage || null,
      status: consoleStatusOf(status),
      error: null,
    }
    : {
      turns: replay.turns,
      pendingSay: replay.pendingSay || '',
      usage: replay.usage,
      status: replay.status,
      error: replay.error,
    };
  return (
    <Modal
      open={open}
      footer={null}
      width="min(96vw, 1100px)"
      onCancel={onClose}
      // Closing unmounts the embedded transcript (no hidden Bubble.List /
      // shortcut listener lingers); reopening starts from a fresh replay.
      destroyOnHidden
      title={(
        <span style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
          <Typography.Link onClick={onClose}>← back</Typography.Link>
          {' · 🤖 ' + name + ' · ' + status}
          <Tag color={statusColorOf(status)} style={{ marginLeft: 8 }}>{status}</Tag>
        </span>
      )}
    >
      <div style={{ maxHeight: '70vh', overflowY: 'auto' }}>
        <LiveTranscriptFlow {...flow} emptyText="暂无子会话事件" />
      </div>
    </Modal>
  );
}

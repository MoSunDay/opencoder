// subagentView.jsx — the subagent drill-in VIEW (TUI chat.rs drill-in
// parity). `[→ view]` on a 🤖 block or `/subtasks` drawer opens a full-width
// modal showing the child session as a REAL sub-transcript, plus a bottom
// Steering bar for `running` subagents (`POST /api/sessions/:id/subagents/:task_id/steer`,
// supporting text + validated image attachments up to 6 / 4 MiB each / 36 MiB body).
import { Alert, Tag, Typography } from 'antd';
import { useEffect, useRef, useState } from 'react';
import { apiGet, apiPost } from './api.js';
import { attachmentDataUrls, describeSendError } from './chat/attachments.js';
import { ConversationInput } from './chat/conversationInput.jsx';
import { useChatAttachments } from './chat/useChatAttachments.js';
import { err, ok } from './notice.js';
import { emptyStream, reduceFrame, snapshotTurns } from './reduce.js';
import { openStream } from './sse.js';
import { statusColorOf } from './subagentBlock.jsx';
import { LiveTranscriptFlow } from './transcript.jsx';
import { MONO_VAR } from './ui/mono.js';
import { useCanEdit } from './ui/permissions.jsx';
import { ResponsiveSheet } from './ui/responsiveSheet.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from './ui/useMediaQuery.js';

function consoleStatusOf(status) {
  if (status === 'running') {
    return 'streaming';
  }
  return status === 'done' || status === 'error' ? status : null;
}

export function SubagentViewModal({ turn, open, onClose, sessionId, onNotice, onSteered }) {
  const canEdit = useCanEdit();
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const t = turn || {};
  const childSessionId = t.childSessionId || null;
  const taskId = t.id || null;
  const hasLive = Array.isArray(t.events) && t.events.length > 0;
  const [replay, setReplay] = useState(emptyStream);
  const [steerInput, setSteerInput] = useState('');
  const [steering, setSteering] = useState(false);
  const [steerError, setSteerError] = useState('');
  const attachments = useChatAttachments();
  const streamRef = useRef(null);

  useEffect(() => {
    if (!open) {
      setSteerError('');
      return undefined;
    }
    if (!childSessionId || hasLive) {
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
  const canSteer = Boolean(status === 'running' && sessionId && taskId && canEdit);

  const submitSteer = async (rawText) => {
    if (!canSteer || steering) return;
    const prompt = String(rawText ?? steerInput).trim();
    const images = attachmentDataUrls(attachments.list);
    if (!prompt && images.length === 0) return;
    setSteering(true);
    setSteerError('');
    try {
      const body = images.length ? { prompt, images } : { prompt };
      await apiPost(
        '/api/sessions/' + encodeURIComponent(sessionId) + '/subagents/' + encodeURIComponent(taskId) + '/steer',
        body,
      );
      setSteerInput('');
      attachments.clear();
      onNotice?.(ok(`已向子代理 ${name} 发送转向指令`));
      onSteered?.(taskId);
    } catch (e) {
      const msg = images.length ? describeSendError(e) : ('子代理转向失败: ' + ((e && e.message) || '未知错误'));
      setSteerError(msg);
      onNotice?.(err(msg));
    } finally {
      setSteering(false);
    }
  };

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
    <ResponsiveSheet
      open={open}
      variant="fullscreen"
      footer={null}
      width="min(96vw, 1100px)"
      onClose={onClose}
      destroyOnHidden
      bodyStyle={narrow ? { display: 'flex', flexDirection: 'column', minHeight: 0, height: '100%', padding: 12 } : undefined}
      title={(
        <span style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
          <Typography.Link onClick={onClose}>← back</Typography.Link>
          {' · 🤖 ' + name + ' · ' + status}
          <Tag color={statusColorOf(status)} style={{ marginLeft: 8 }}>{status}</Tag>
        </span>
      )}
    >
      <div style={narrow ? { flex: 1, minHeight: 0, overflowY: 'auto' } : { maxHeight: canSteer ? '56vh' : '70vh', overflowY: 'auto' }}>
        <LiveTranscriptFlow {...flow} emptyText="暂无子会话事件" />
      </div>
      {canSteer ? (
        <div
          className="oc-subagent-steer-bar"
          style={{ marginTop: 12, paddingTop: 10, borderTop: '1px solid var(--oc-border)', flexShrink: 0 }}
        >
          {steerError ? (
            <Alert type="error" showIcon closable title={steerError} onClose={() => setSteerError('')} style={{ marginBottom: 8 }} />
          ) : null}
          <ConversationInput
            value={steerInput}
            onChange={setSteerInput}
            onSubmit={submitSteer}
            loading={steering}
            disabled={steering}
            placeholder="向运行中的子代理发送转向指令（Enter 发送，Shift+Enter 换行）"
            attachments={attachments.list}
            attachError={attachments.error}
            attachHint={attachments.hint}
            attachProcessing={attachments.processing}
            onAttachFiles={attachments.addFiles}
            onAttachText={attachments.addText}
            onRemoveAttachment={attachments.remove}
          />
        </div>
      ) : null}
    </ResponsiveSheet>
  );
}

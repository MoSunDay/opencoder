// questionModal.jsx — model-asked question dialog (TUI ask_user parity).
// Polls GET /api/sessions/:id/questions while a run is active; when the agent
// blocks on an open question, opens an un-dismissable dialog (desktop Modal /
// mobile Bottom Sheet) with the preset options + a free-text input + Skip.
// Resolving posts /answer or /skip and re-polls immediately in case the model
// queued a second question in the same turn.
//
// There is intentionally NO close ✕, NO backdrop click, NO Esc close: the
// agent is literally parked on this promise until the user answers or skips,
// so closing the dialog without resolving would strand the run. Unmounting or
// ending the run clears the dialog.

import { Button, Input, Typography } from 'antd';
import { useCallback, useEffect, useRef, useState } from 'react';
import { apiGet, apiPost } from './api.js';
import { ResponsiveSheet } from './ui/responsiveSheet.jsx';

const { Text, Paragraph } = Typography;

const POLL_MS = 2000;

/// The question to render: the first entry with a question body. Accepts a
/// raw poll response ({questions} missing on {} fallbacks / 404) — pure so
/// vitest pins the selection rule without a DOM.
export function openQuestionOf(pollState) {
  const st = pollState || {};
  const list = Array.isArray(st.questions) ? st.questions : [];
  return list.find((q) => q && (q.question || q.id)) || null;
}

export function QuestionModal({ sessionId, active, refreshSignal = 0, onQuestionChange }) {
  const [question, setQuestion] = useState(null);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const poll = useCallback(async () => {
    if (!sessionId) {
      return;
    }
    try {
      const j = await apiGet('/api/sessions/' + encodeURIComponent(sessionId) + '/questions');
      if (aliveRef.current) {
        setQuestion(openQuestionOf(j));
      }
    } catch {
      // 404 (session gone) or transient failure — keep quiet, retry on tick.
    }
  }, [sessionId]);

  useEffect(() => {
    if (!active || !sessionId) {
      setQuestion(null);
      setText('');
      return undefined;
    }
    poll();
    const timer = setInterval(poll, POLL_MS);
    const onResume = () => {
      if (typeof document === 'undefined' || document.visibilityState === 'visible') {
        poll();
      }
    };
    if (typeof document !== 'undefined') document.addEventListener('visibilitychange', onResume);
    if (typeof window !== 'undefined') window.addEventListener('online', onResume);
    return () => {
      clearInterval(timer);
      if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', onResume);
      if (typeof window !== 'undefined') window.removeEventListener('online', onResume);
    };
  }, [active, sessionId, poll]);

  useEffect(() => {
    if (active && sessionId && refreshSignal > 0) {
      poll();
    }
  }, [active, sessionId, refreshSignal, poll]);

  useEffect(() => {
    onQuestionChange?.(Boolean(question));
  }, [question, onQuestionChange]);

  useEffect(() => () => {
    onQuestionChange?.(false);
  }, [onQuestionChange]);

  const resolve = useCallback(async (action, body) => {
    if (!question || !sessionId) {
      return;
    }
    setBusy(true);
    try {
      await apiPost(
        '/api/sessions/' + encodeURIComponent(sessionId)
          + '/questions/' + encodeURIComponent(question.id) + '/' + action,
        body,
      );
    } catch {
      // 404 = already resolved elsewhere — the re-poll below converges.
    }
    setBusy(false);
    setText('');
    setQuestion(null);
    poll();
  }, [question, sessionId, poll]);

  const answer = (value) => resolve('answer', { answer: String(value || '') });
  const skip = () => resolve('skip', {});

  return (
    <ResponsiveSheet
      title="模型提问"
      open={!!question}
      closable={false}
      maskClosable={false}
      keyboard={false}
      footer={null}
      destroyOnHidden
      rootClassName="oc-question-sheet"
    >
      {question ? (
        <div className="oc-question-body">
          <Paragraph style={{ marginBottom: 12, whiteSpace: 'pre-wrap' }}>{question.question || ''}</Paragraph>
          <div className="oc-question-options">
            {(question.options || []).map((opt) => (
              <Button
                key={opt}
                block
                disabled={busy}
                className="oc-question-option-btn"
                style={{
                  marginBottom: 8,
                  textAlign: 'left',
                  whiteSpace: 'normal',
                  height: 'auto',
                  minHeight: 44,
                  lineHeight: 1.4,
                  padding: '10px 12px',
                }}
                onClick={() => answer(opt)}
              >
                {opt}
              </Button>
            ))}
          </div>
          <div className="oc-question-custom-bar">
            <Input
              value={text}
              disabled={busy}
              placeholder="或输入自定义回答…"
              onChange={(e) => setText(e.target.value)}
              onPressEnter={() => text.trim() && answer(text.trim())}
            />
            <Button type="primary" disabled={busy || !text.trim()} onClick={() => answer(text.trim())}>提交</Button>
            <Button disabled={busy} onClick={skip}>跳过</Button>
          </div>
          <Text type="secondary" style={{ fontSize: 12 }}>回答或跳过后才会继续执行</Text>
        </div>
      ) : null}
    </ResponsiveSheet>
  );
}

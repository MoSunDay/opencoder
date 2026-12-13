import { Fragment, memo, useMemo } from 'react';
import { formatRunDuration } from '../chat/sessionStatus.js';
import { textRows } from './markdown.js';
import { Markdown } from '../project/markdown.jsx';
import { CopyButton } from '../ui/copyButton.jsx';
import { MONO_VAR } from '../ui/mono.js';

export function TextRows({ rows }) {
  return (
    <div className="transcript-text" style={{ fontFamily: MONO_VAR, fontSize: 13, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
      {rows.map((row, i) => (
        <Fragment key={i}>
          {i ? '\n' : null}
          {row.map((part, j) => {
            const style = {
              color: part.muted ? 'var(--oc-text-tertiary)' : part.heading ? 'var(--oc-heading)' : part.code || part.link ? 'var(--oc-primary)' : undefined,
              fontStyle: part.italic ? 'italic' : undefined,
              textDecoration: part.strike ? 'line-through' : part.link ? 'underline' : undefined,
            };
            return part.bold ? <strong key={j} style={style}>{part.text}</strong> : <span key={j} style={style}>{part.text}</span>;
          })}
        </Fragment>
      ))}
    </div>
  );
}

export const AssistantText = memo(function AssistantText({ turn, hideHeader = false }) {
  const rows = useMemo(() => textRows(turn.text, true), [turn.text]);
  const durLabel = !turn.open && typeof turn.turnDurationMs === 'number' && turn.turnDurationMs >= 1000
    ? formatRunDuration(turn.turnDurationMs)
    : '';
  const header = !hideHeader ? (
    <div className="oc-tui-say-standalone-header" style={{ fontFamily: MONO_VAR }}>
      {'❯ Say:'}
      {durLabel ? <span className="oc-tui-turn-dur"> · {durLabel}</span> : null}
    </div>
  ) : null;
  if (turn.open === true) {
    return (
      <div className="oc-assistant-say">
        {header}
        <div className={hideHeader ? undefined : 'oc-tui-say-body'}>
          <TextRows rows={rows} />
        </div>
      </div>
    );
  }
  const cleanText = String(turn.text || '');
  return (
    <div className="oc-assistant-say">
      {header}
      <div className={hideHeader ? undefined : 'oc-tui-say-body'}>
        <Markdown text={cleanText} />
        {cleanText.trim() ? (
          <div className="oc-msg-actions">
            <CopyButton text={cleanText} ariaLabel="复制消息" className="oc-msg-copy-btn" />
          </div>
        ) : null}
      </div>
    </div>
  );
});

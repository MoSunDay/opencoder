import { Fragment, useMemo } from 'react';
import { textRows } from './markdown.js';
import { Markdown } from '../project/markdown.jsx';
import { CopyButton } from '../ui/copyButton.jsx';
import { MONO_VAR } from '../ui/mono.js';

export function TextRows({ rows }) {
  return <div className="transcript-text" style={{ fontFamily: MONO_VAR, fontSize: 13, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
    {rows.map((row, i) => <Fragment key={i}>
      {i ? '\n' : null}
      {row.map((part, j) => {
        const style = {
          color: part.muted ? 'var(--oc-text-tertiary)' : part.heading ? 'var(--oc-heading)' : part.code || part.link ? 'var(--oc-primary)' : undefined,
          fontStyle: part.italic ? 'italic' : undefined,
          textDecoration: part.strike ? 'line-through' : part.link ? 'underline' : undefined,
        };
        return part.bold ? <strong key={j} style={style}>{part.text}</strong> : <span key={j} style={style}>{part.text}</span>;
      })}
    </Fragment>)}
  </div>;
}

export function AssistantText({ turn }) {
  const rows = useMemo(() => textRows(turn.text, true), [turn.text]);
  if (turn.open === true) return <TextRows rows={rows} />;
  const cleanText = String(turn.text || '');
  return (
    <div className="oc-assistant-say">
      <Markdown text={cleanText} />
      {cleanText.trim() ? (
        <div className="oc-msg-actions">
          <CopyButton text={cleanText} ariaLabel="复制消息" className="oc-msg-copy-btn" />
        </div>
      ) : null}
    </div>
  );
}

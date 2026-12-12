// chat/CommandMenuPopover.jsx — Composer 上方 / $ @ 命令补全浮层（纯展示组件，无 class）。
import { Typography } from 'antd';
import { MONO_VAR } from '../ui/mono.js';

const { Text } = Typography;

export function CommandMenuPopover({ entries = [], onPick }) {
  if (!Array.isArray(entries) || entries.length === 0) return null;
  return (
    <div
      className="oc-chat-command-menu"
      style={{
        position: 'absolute', bottom: '100%', left: 0, right: 0, marginBottom: 4,
        background: 'var(--oc-panel-bg)', border: '1px solid var(--oc-border)', borderRadius: 8,
        boxShadow: '0 4px 16px rgba(0,0,0,0.08)', zIndex: 20,
        maxHeight: 264, overflow: 'auto',
      }}
    >
      {entries.map((entry) => (
        <div
          key={entry.cmd}
          className="oc-chat-command-row"
          data-cmd={entry.cmd}
          style={{ padding: '6px 12px', cursor: 'pointer', display: 'flex', gap: 8, alignItems: 'baseline' }}
          onClick={() => onPick?.(entry)}
        >
          <Text strong style={{ fontFamily: MONO_VAR }}>{entry.cmd}</Text>
          <Text type="secondary" style={{ fontSize: 12 }}>{entry.desc}</Text>
        </div>
      ))}
    </div>
  );
}

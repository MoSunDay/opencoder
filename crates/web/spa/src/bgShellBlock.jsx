// bgShellBlock.jsx — 转录流内的后台 Shell 紧凑卡片与 Compaction 压缩块上方折叠组（纯函数组件，无 class）。
import { createContext, useContext, useState } from 'react';
import { Button, Collapse, Space, Tag, Typography } from 'antd';
import { bgStatusColor, bgStatusLabel, normalizeBgStatus } from './chat/bgModel.js';
import { formatRunDuration } from './chat/sessionStatus.js';
import { MONO_VAR } from './ui/mono.js';

const { Text } = Typography;

/// Optional callback injected by TranscriptView so clicking a bg card opens /bg drawer.
export const BgOpenContext = createContext(null);

function foldIcon({ isActive }) {
  return (
    <span aria-hidden="true" style={{ fontFamily: MONO_VAR, fontSize: 12, color: 'var(--oc-text-tertiary)' }}>
      {isActive ? '▾' : '▸'}
    </span>
  );
}

export function BgShellBlock({ turn }) {
  const onOpenBg = useContext(BgOpenContext);
  if (!turn) return null;
  const status = normalizeBgStatus(turn.status, turn.ok ?? null, Boolean(turn.cancelled));
  const exitCode = Number.isInteger(turn.exitCode) ? turn.exitCode : null;
  const startedAt = Number.isFinite(turn.startedAt) ? turn.startedAt : 0;
  const completedAt = Number.isFinite(turn.completedAt) ? turn.completedAt : null;
  const durationMs = startedAt > 0 && completedAt != null ? Math.max(0, completedAt - startedAt) : 0;
  const id = turn.id || turn.bgId || 'bg';

  return (
    <div
      className="oc-bg-inline-card"
      data-bg-shell-block={id}
      data-bg-status={status}
      style={{
        marginTop: 6,
        padding: '6px 10px',
        border: '1px solid var(--oc-border)',
        borderRadius: 8,
        display: 'flex',
        flexDirection: 'column',
        gap: 4,
        minWidth: 0,
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
        <Space size={6} wrap>
          <Text strong style={{ fontFamily: MONO_VAR, fontSize: 12 }}>↳ bg [{id}]</Text>
          <Tag color={bgStatusColor(status)} style={{ marginInlineEnd: 0 }}>
            {bgStatusLabel(status, exitCode)}
          </Tag>
          {durationMs > 0 ? (
            <Text type="secondary" style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
              {formatRunDuration(durationMs)}
            </Text>
          ) : null}
        </Space>
        {onOpenBg ? (
          <Button size="small" type="link" style={{ padding: 0, height: 'auto' }} onClick={() => onOpenBg(id)}>
            查看 /bg
          </Button>
        ) : null}
      </div>
      {turn.command ? (
        <Text
          type="secondary"
          style={{ fontFamily: MONO_VAR, fontSize: 12, overflowWrap: 'anywhere', wordBreak: 'break-word' }}
        >
          $ {turn.command}
        </Text>
      ) : null}
      {turn.summary ? (
        <Text type="secondary" style={{ fontSize: 12, overflowWrap: 'anywhere' }}>
          {turn.summary}
        </Text>
      ) : null}
    </div>
  );
}

/// Compaction 压缩块上方的连续历史后台 Shell 默认折叠为单行标题，点击可展开/收起。
export function BgShellFoldGroup({ turn }) {
  const shells = Array.isArray(turn?.shells) ? turn.shells : [];
  const [open, setOpen] = useState(false);
  if (shells.length === 0) return null;

  return (
    <div data-bg-shell-fold-group style={{ marginTop: 6 }}>
      <Collapse
        expandIcon={foldIcon}
        size="small"
        ghost
        activeKey={open ? ['bg_fold'] : []}
        onChange={() => setOpen((v) => !v)}
        items={[{
          key: 'bg_fold',
          label: (
            <span style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
              {`bg shells (${shells.length})`}
            </span>
          ),
          children: (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              {shells.map((shell, idx) => (
                <BgShellBlock key={shell.id || idx} turn={shell} />
              ))}
            </div>
          ),
        }]}
      />
    </div>
  );
}

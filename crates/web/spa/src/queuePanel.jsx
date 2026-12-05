import { EditButton } from './ui/permissions.jsx';
// queuePanel.jsx — TUI queue-panel parity over HTTP: what is still pending
// for the active LOCAL session, one row per admitted input, deletable and
// (queue-only) reorderable before the drain consumes it. Endpoints
// (crates/web/src/api_inputs.rs):
//   GET    /api/sessions/:id/inputs?delivery=steer|queue → {inputs}
//   DELETE /api/sessions/:id/inputs/:seq                 → {ok}
//   POST   /api/sessions/:id/inputs/reorder {a,b}        → {ok}
//   POST   /api/sessions/:id/steer                       → {ok, action}
// chat.jsx bumps `refreshSignal` on every queue_consumed/steer_consumed
// frame — the refresh here is pull-only, never stream-coupled.
// `›` (立即吸收, TUI steer-now parity) hits POST /steer: the response `action`
// names what happened (started = a drain was spawned to consume the pending
// input now; steered / cancelled_children / cancelled_children_and_steered =
// the running turn was interrupted / its subagents cancelled so the steer is
// absorbed at the next boundary; noop = nothing pending) — surfaced through
// onNotice, then the panel refreshes. `planActive` folds the whole panel
// away (TUI queue fold hides in plan mode, nothing gets absorbed there).
// Auto-expand (TUI rearm_queue_fold parity): rows going 0 → N pop the panel
// open, so a newly admitted row is never hidden behind a stale fold.

import { Tag, Typography } from 'antd';
import { useCallback, useEffect, useRef, useState } from 'react';
import { apiDel, apiGet, apiPost } from './api.js';
import { err, info, ok } from './notice.js';

const { Text } = Typography;

const DELIVERY_LABEL = { steer: { text: 'steer', color: 'blue' }, queue: { text: 'queue', color: 'orange' } };

/// Raw inputs → normalized rows (stable field names, finite seq only).
/// Missing/None payload degrades to [] so a {} router fallback never throws.
export function rowsFromInputs(inputs) {
  const list = Array.isArray(inputs) ? inputs : [];
  return list
    .filter((i) => i && Number.isFinite(i.seq))
    .map((i) => ({
      seq: i.seq,
      delivery: i.delivery === 'queue' ? 'queue' : 'steer',
      prompt: String(i.prompt || ''),
    }));
}

function DeliveryTag({ delivery }) {
  const meta = DELIVERY_LABEL[delivery] || DELIVERY_LABEL.steer;
  return <Tag color={meta.color} style={{ marginRight: 8 }}>{meta.text}</Tag>;
}

function Row({ row, index, rows, delivery, onDelete, onReorder }) {
  const loneQueue = delivery === 'queue' && rows.length < 2;
  const move = (dir) => {
    const other = rows[index + dir];
    if (!other) {
      return; // already at the edge — nothing to swap with
    }
    onReorder(row.seq, other.seq);
  };
  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 4, padding: '2px 0' }}>
      <DeliveryTag delivery={row.delivery} />
      <Text style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={row.prompt}>
        {row.prompt}
      </Text>
      {delivery === 'queue' ? (
        <>
          <EditButton size="small" type="text" aria-label="上移" disabled={loneQueue || index === 0} onClick={() => move(-1)}>↑</EditButton>
          <EditButton size="small" type="text" aria-label="下移" disabled={loneQueue || index === rows.length - 1} onClick={() => move(1)}>↓</EditButton>
        </>
      ) : null}
      <EditButton size="small" type="text" danger aria-label="移除" onClick={() => onDelete(row.seq)}>删除</EditButton>
    </div>
  );
}

export function QueuePanel({ sessionId, refreshSignal, planActive, onNotice }) {
  const [rows, setRows] = useState([]);
  const [open, setOpen] = useState(true);
  // Previous row count for the 0 → N auto-expand (see the effect below).
  const prevCount = useRef(0);

  const refresh = useCallback(async () => {
    if (!sessionId) {
      setRows([]);
      return;
    }
    const base = '/api/sessions/' + encodeURIComponent(sessionId) + '/inputs';
    try {
      const [steer, queue] = await Promise.all([
        apiGet(base + '?delivery=steer'),
        apiGet(base + '?delivery=queue'),
      ]);
      setRows(rowsFromInputs((steer && steer.inputs || []).concat((queue && queue.inputs) || [])));
    } catch {
      // Session gone / mid-drain 409 — keep the last known rows.
    }
  }, [sessionId]);

  useEffect(() => {
    refresh();
  }, [refresh, refreshSignal]);

  // rearm_queue_fold parity: a newly admitted row (rows 0 → N) pops the
  // panel open; while rows stay pending the user's fold choice stands.
  useEffect(() => {
    if (prevCount.current === 0 && rows.length > 0) {
      setOpen(true);
    }
    prevCount.current = rows.length;
  }, [rows]);

  /// `›` — absorb the pending input now (POST /steer). The `action` names
  /// the outcome; a real action reads as success, noop as info. The refresh
  /// below converges the rows (a started drain consumes them asynchronously).
  const steerNow = async () => {
    if (!sessionId) return;
    try {
      const j = await apiPost('/api/sessions/' + encodeURIComponent(sessionId) + '/steer');
      const action = j && j.action;
      const text = action === 'started' ? '已启动排空，将立即消费待处理输入'
        : action === 'steered' ? '已中断当前轮次，steer 将立即被吸收'
        : action === 'cancelled_children' ? '已请求取消子代理，等待轮次边界吸收'
        : action === 'cancelled_children_and_steered' ? '已中断当前轮次并取消子代理'
        : '暂无可立即吸收的待处理输入';
      if (onNotice) onNotice(action && action !== 'noop' ? ok(text) : info(text));
    } catch (e) {
      if (onNotice) onNotice(err('立即吸收失败: ' + ((e && e.message) || '')));
    }
    refresh();
  };

  const remove = async (seq) => {
    if (!sessionId) {
      return;
    }
    try {
      await apiDel('/api/sessions/' + encodeURIComponent(sessionId) + '/inputs/' + seq);
    } catch {
      // 404 = already consumed — the refresh below converges the list.
    }
    refresh();
  };

  const reorder = async (a, b) => {
    if (!sessionId || a === b) {
      return;
    }
    try {
      await apiPost('/api/sessions/' + encodeURIComponent(sessionId) + '/inputs/reorder', { a, b });
    } catch {
      // Refusals surface on the next refresh; never block the panel.
    }
    refresh();
  };

  if (!sessionId) {
    return null;
  }
  if (planActive) {
    return null; // plan mode: the queue fold is hidden (TUI parity)
  }
  const steerRows = rows.filter((r) => r.delivery === 'steer');
  const queueRows = rows.filter((r) => r.delivery === 'queue');
  return (
    <div style={{ marginTop: 12, border: '1px solid var(--oc-border)', borderRadius: 10, padding: '8px 12px' }}>
      <div
        style={{ display: 'flex', alignItems: 'center', cursor: 'pointer', userSelect: 'none' }}
        onClick={() => setOpen((o) => !o)}
      >
        <Text strong style={{ fontSize: 12 }}>待处理输入</Text>
        <Tag style={{ marginLeft: 8 }} color={DELIVERY_LABEL.steer.color}>{'steer ' + steerRows.length}</Tag>
        <Tag color={DELIVERY_LABEL.queue.color}>{'queue ' + queueRows.length}</Tag>
        {rows.length > 0 ? (
          // stopPropagation: absorb now, never toggle the fold underneath.
          <EditButton size="small" type="text" aria-label="立即吸收" style={{ marginLeft: 'auto' }} onClick={(e) => { e.stopPropagation(); steerNow(); }}>›</EditButton>
        ) : null}
        <Text type="secondary" style={{ marginLeft: 'auto', fontSize: 12 }}>{open ? '收起 ▾' : '展开 ▸'}</Text>
      </div>
      {open ? (
        <div style={{ marginTop: 4 }}>
          {rows.length === 0 ? <Text type="secondary">暂无待处理输入</Text> : null}
          {steerRows.map((row, i) => (
            <Row key={'steer:' + row.seq} row={row} index={i} rows={steerRows} delivery="steer"
              onDelete={remove} onReorder={reorder} />
          ))}
          {queueRows.map((row, i) => (
            <Row key={'queue:' + row.seq} row={row} index={i} rows={queueRows} delivery="queue"
              onDelete={remove} onReorder={reorder} />
          ))}
        </div>
      ) : null}
    </div>
  );
}

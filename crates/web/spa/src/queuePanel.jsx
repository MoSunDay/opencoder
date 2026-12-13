// queuePanel.jsx — TUI queue-panel parity over HTTP (pure functional, no class):
// pending steer + queue inputs for the active session, supporting:
//   GET    /api/sessions/:id/inputs?delivery=steer|queue → {inputs}
//   DELETE /api/sessions/:id/inputs/:seq                 → {ok}
//   POST   /api/sessions/:id/inputs/reorder {a,b}        → {ok}
//   POST   /api/sessions/:id/steer                       → {ok, action}
// Plus optional edit-recall (`onEditRow`): deletes the pending row and loads
// its prompt back into the composer only after DELETE succeeds.
// Every mutation is guarded against duplicate concurrent clicks with local
// loading feedback, surfaces real errors on failure, and always resyncs from
// GET /inputs so entries are never silently dropped.
import { Alert, Tag, Typography } from 'antd';
import { useCallback, useEffect, useRef, useState } from 'react';
import { apiDel, apiGet, apiPost } from './api.js';
import { err, info, ok } from './notice.js';
import { EditButton } from './ui/permissions.jsx';
import './chat/queuePanel.css';

const { Text } = Typography;

const DELIVERY_LABEL = {
  steer: { text: 'steer', color: 'blue' },
  queue: { text: 'queue', color: 'orange' },
};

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

/// Pure helper: swap two queue rows by seq without mutating input array.
export function swapQueueRows(rows, seqA, seqB) {
  const list = Array.isArray(rows) ? rows : [];
  const idxA = list.findIndex((r) => r.seq === seqA);
  const idxB = list.findIndex((r) => r.seq === seqB);
  if (idxA < 0 || idxB < 0 || idxA === idxB) return list;
  const next = list.slice();
  const tmp = next[idxA];
  next[idxA] = next[idxB];
  next[idxB] = tmp;
  return next;
}

function DeliveryTag({ delivery }) {
  const meta = DELIVERY_LABEL[delivery] || DELIVERY_LABEL.steer;
  return <Tag color={meta.color} style={{ marginInlineEnd: 0, flexShrink: 0 }}>{meta.text}</Tag>;
}

function Row({ row, index, rows, delivery, pendingOps, onDelete, onReorder, onEdit }) {
  const loneQueue = delivery === 'queue' && rows.length < 2;
  const prevRow = rows[index - 1];
  const nextRow = rows[index + 1];
  const upKey = prevRow ? `reorder:${row.seq}:${prevRow.seq}` : '';
  const downKey = nextRow ? `reorder:${row.seq}:${nextRow.seq}` : '';
  const delKey = `delete:${row.seq}`;
  const editKey = `edit:${row.seq}`;
  const rowBusy = pendingOps.has(delKey) || pendingOps.has(editKey)
    || (upKey && pendingOps.has(upKey)) || (downKey && pendingOps.has(downKey));

  const move = (event, dir) => {
    event.stopPropagation();
    const other = rows[index + dir];
    if (!other) return;
    onReorder(row.seq, other.seq);
  };

  return (
    <div className="oc-queue-row" data-seq={row.seq} data-delivery={row.delivery}>
      <DeliveryTag delivery={row.delivery} />
      <Text className="oc-queue-row-text" title={row.prompt}>
        {row.prompt}
      </Text>
      <div className="oc-queue-row-actions" onClick={(e) => e.stopPropagation()}>
        {onEdit ? (
          <EditButton
            size="small"
            type="text"
            className="oc-queue-action-btn"
            aria-label="编辑"
            loading={pendingOps.has(editKey)}
            disabled={rowBusy}
            onClick={(e) => { e.stopPropagation(); onEdit(row); }}
          >
            编辑
          </EditButton>
        ) : null}
        {delivery === 'queue' ? (
          <>
            <EditButton
              size="small"
              type="text"
              className="oc-queue-action-btn"
              aria-label="上移"
              loading={Boolean(upKey && pendingOps.has(upKey))}
              disabled={loneQueue || index === 0 || rowBusy}
              onClick={(e) => move(e, -1)}
            >
              ↑
            </EditButton>
            <EditButton
              size="small"
              type="text"
              className="oc-queue-action-btn"
              aria-label="下移"
              loading={Boolean(downKey && pendingOps.has(downKey))}
              disabled={loneQueue || index === rows.length - 1 || rowBusy}
              onClick={(e) => move(e, 1)}
            >
              ↓
            </EditButton>
          </>
        ) : null}
        <EditButton
          size="small"
          type="text"
          danger
          className="oc-queue-action-btn"
          aria-label="移除"
          loading={pendingOps.has(delKey)}
          disabled={rowBusy}
          onClick={(e) => { e.stopPropagation(); onDelete(row.seq); }}
        >
          删除
        </EditButton>
      </div>
    </div>
  );
}

export function QueuePanel({ sessionId, refreshSignal, planActive, onNotice, onEditRow, interruptLatched = false, onSteerSubmitted , hideWhenEmpty = false }) {
  const [rows, setRows] = useState([]);
  const [open, setOpen] = useState(true);
  const [opError, setOpError] = useState('');
  const [pendingOps, setPendingOps] = useState(() => new Set());
  const inFlightRef = useRef(new Set());
  const prevCount = useRef(0);
  const refreshReqRef = useRef(0);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    return () => { aliveRef.current = false; };
  }, []);

  const beginOp = (key) => {
    if (inFlightRef.current.has(key)) return false;
    inFlightRef.current.add(key);
    setPendingOps(new Set(inFlightRef.current));
    return true;
  };

  const endOp = (key) => {
    inFlightRef.current.delete(key);
    if (aliveRef.current) setPendingOps(new Set(inFlightRef.current));
  };

  const refresh = useCallback(async ({ clearError = false } = {}) => {
    const reqId = ++refreshReqRef.current;
    if (!sessionId) {
      setRows([]);
      setOpError('');
      return;
    }
    const base = '/api/sessions/' + encodeURIComponent(sessionId) + '/inputs';
    try {
      const [steer, queue] = await Promise.all([
        apiGet(base + '?delivery=steer'),
        apiGet(base + '?delivery=queue'),
      ]);
      if (!aliveRef.current || refreshReqRef.current !== reqId) return;
      setRows(rowsFromInputs((steer && steer.inputs || []).concat((queue && queue.inputs) || [])));
      if (clearError) setOpError('');
    } catch {
      // Keep the last known rows rather than rendering a misleading empty list.
    }
  }, [sessionId]);

  useEffect(() => {
    inFlightRef.current.clear();
    setPendingOps(new Set());
    setOpError('');
    refresh({ clearError: true });
  }, [refresh, refreshSignal]);

  // rearm_queue_fold parity: a newly admitted row (rows 0 → N) pops the
  // panel open; while rows stay pending the user's fold choice stands.
  useEffect(() => {
    if ((prevCount.current === 0 && rows.length > 0) || (interruptLatched && rows.length > 0)) {
      setOpen(true);
    }
    prevCount.current = rows.length;
  }, [rows, interruptLatched]);

  const steerNow = async () => {
    if (!sessionId || !beginOp('steer')) return;
    setOpError('');
    try {
      const j = await apiPost('/api/sessions/' + encodeURIComponent(sessionId) + '/steer');
      const action = j && j.action;
      const text = action === 'started' ? '已启动排空，将立即消费待处理输入'
        : action === 'steered' ? '已中断当前轮次，steer 将立即被吸收'
        : action === 'cancelled_children' ? '已请求取消子代理，等待轮次边界吸收'
        : action === 'cancelled_children_and_steered' ? '已中断当前轮次并取消子代理'
        : '暂无可立即吸收的待处理输入';
      if (action && action !== 'noop') {
        onSteerSubmitted?.(action);
      }
      onNotice?.(action && action !== 'noop' ? ok(text) : info(text));
    } catch (e) {
      const msg = '立即吸收失败: ' + ((e && e.message) || '未知错误');
      setOpError(msg);
      onNotice?.(err(msg));
    } finally {
      endOp('steer');
      refresh();
    }
  };

  const remove = async (seq) => {
    if (!sessionId) return;
    const key = `delete:${seq}`;
    if (!beginOp(key)) return;
    setOpError('');
    try {
      await apiDel('/api/sessions/' + encodeURIComponent(sessionId) + '/inputs/' + seq);
    } catch (e) {
      const msg = '删除待处理输入失败: ' + ((e && e.message) || '未知错误');
      setOpError(msg);
      onNotice?.(err(msg));
    } finally {
      endOp(key);
      refresh();
    }
  };

  const editRow = async (row) => {
    if (!sessionId || !onEditRow || !row) return;
    const key = `edit:${row.seq}`;
    if (!beginOp(key)) return;
    setOpError('');
    try {
      await apiDel('/api/sessions/' + encodeURIComponent(sessionId) + '/inputs/' + row.seq);
      onEditRow(row.prompt);
    } catch (e) {
      const msg = '回填编辑失败: ' + ((e && e.message) || '未知错误');
      setOpError(msg);
      onNotice?.(err(msg));
    } finally {
      endOp(key);
      refresh();
    }
  };

  const reorder = async (a, b) => {
    if (!sessionId || a === b) return;
    const key = `reorder:${a}:${b}`;
    if (!beginOp(key)) return;
    setOpError('');
    try {
      await apiPost('/api/sessions/' + encodeURIComponent(sessionId) + '/inputs/reorder', { a, b });
    } catch (e) {
      const msg = '调整队列顺序失败: ' + ((e && e.message) || '未知错误');
      setOpError(msg);
      onNotice?.(err(msg));
    } finally {
      endOp(key);
      refresh();
    }
  };

  if (!sessionId || planActive) {
    return null;
  }
  if (hideWhenEmpty && rows.length === 0 && !opError) {
    return null;
  }
  const steerRows = rows.filter((r) => r.delivery === 'steer');
  const queueRows = rows.filter((r) => r.delivery === 'queue');

  return (
    <div className="oc-queue-panel">
      <div className="oc-queue-header" onClick={() => setOpen((o) => !o)}>
        <div className="oc-queue-header-meta">
          <Text strong style={{ fontSize: 12 }}>待处理输入</Text>
          <Tag style={{ marginInlineEnd: 0 }} color={DELIVERY_LABEL.steer.color}>{'steer ' + steerRows.length}</Tag>
          <Tag style={{ marginInlineEnd: 0 }} color={DELIVERY_LABEL.queue.color}>{'queue ' + queueRows.length}</Tag>
        </div>
        <div className="oc-queue-header-actions">
          {rows.length > 0 ? (
            <span className="oc-queue-steer-wrap" onClick={(e) => e.stopPropagation()}>
              <EditButton
                size="small"
                type="text"
                className="oc-queue-steer-btn"
                aria-label="立即吸收"
                loading={pendingOps.has('steer')}
                onClick={(e) => { e.stopPropagation(); steerNow(); }}
              >
                ›
              </EditButton>
            </span>
          ) : null}
          <Text type="secondary" className="oc-queue-toggle-btn" style={{ fontSize: 12 }}>
            {open ? '收起 ▾' : '展开 ▸'}
          </Text>
        </div>
      </div>

      {interruptLatched && rows.length > 0 ? (
        <Alert
          className="oc-queue-latch-banner"
          type="warning"
          showIcon
          role="status"
          aria-label="硬取消锁存提示"
          title="已硬取消，已暂停自动续跑"
          description="待处理输入已保留且不会自动提交；点击「立即吸收」或发送新消息即可恢复运行。"
          action={(
            <span onClick={(e) => e.stopPropagation()}>
              <EditButton
                size="small"
                type="primary"
                className="oc-queue-action-btn"
                loading={pendingOps.has('steer')}
                onClick={(e) => { e.stopPropagation(); steerNow(); }}
              >
                立即吸收
              </EditButton>
            </span>
          )}
        />
      ) : null}

      {opError ? (
        <Alert
          className="oc-queue-error"
          type="error"
          showIcon
          closable
          title={opError}
          onClose={() => setOpError('')}
        />
      ) : null}

      {open ? (
        <div className="oc-queue-list">
          {rows.length === 0 ? <Text type="secondary">暂无待处理输入</Text> : null}
          {steerRows.map((row, i) => (
            <Row
              key={'steer:' + row.seq}
              row={row}
              index={i}
              rows={steerRows}
              delivery="steer"
              pendingOps={pendingOps}
              onDelete={remove}
              onReorder={reorder}
              onEdit={onEditRow ? editRow : undefined}
            />
          ))}
          {queueRows.map((row, i) => (
            <Row
              key={'queue:' + row.seq}
              row={row}
              index={i}
              rows={queueRows}
              delivery="queue"
              pendingOps={pendingOps}
              onDelete={remove}
              onReorder={reorder}
              onEdit={onEditRow ? editRow : undefined}
            />
          ))}
        </div>
      ) : null}
    </div>
  );
}

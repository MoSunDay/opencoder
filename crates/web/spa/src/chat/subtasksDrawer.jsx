// chat/subtasksDrawer.jsx — /subtasks 子任务汇总管理抽屉（纯函数组件，无 class）。
//
// 对齐 TUI /subtasks 管理视图：
//   - 拉取 GET /api/sessions/:id/subagents 并与实时流 turns 合并；
//   - 展示子任务别名、角色、状态、耗时、token 摘要与输出预览；
//   - 支持手动刷新、双击确认取消（POST .../cancel）、下钻 SubagentViewModal（含实时 Steering）、
//     以及一键将已完成子任务摘要追加回主输入框。
import { useCallback, useEffect, useState } from 'react';
import { Alert, Button, Drawer, Empty, Space, Spin, Tag, Typography } from 'antd';
import { apiGet, apiPost } from '../api.js';
import { err, ok } from '../notice.js';
import { statusColorOf, summaryTextOf, usageTextOf } from '../subagentBlock.jsx';
import { armTimeLeft, nextCancelClick } from '../subagentCancel.js';
import { SubagentViewModal } from '../subagentView.jsx';
import { MONO_VAR } from '../ui/mono.js';
import { EditButton, useCanEdit } from '../ui/permissions.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import { formatSubtaskSummaryAppend, mergeSubtasks, subtaskToTurn } from './subtasksModel.js';

const { Paragraph, Text } = Typography;

function SubtaskRow({ item, sessionId, canEdit, onView, onAppend, onCancelled, onNotice }) {
  const [arm, setArm] = useState(null);
  const [cancelling, setCancelling] = useState(false);

  useEffect(() => {
    if (!arm) return undefined;
    const timer = setTimeout(() => setArm((a) => (a === arm ? null : a)), armTimeLeft(arm, Date.now()));
    return () => clearTimeout(timer);
  }, [arm]);

  const handleCancelClick = async () => {
    const { arm: nextArm, fire } = nextCancelClick(arm, item.id, Date.now());
    setArm(nextArm);
    if (!fire || cancelling || !sessionId) return;
    setCancelling(true);
    try {
      await apiPost(
        '/api/sessions/' + encodeURIComponent(sessionId) + '/subagents/' + encodeURIComponent(item.id) + '/cancel',
      );
      onNotice?.(ok(`已请求取消子任务 ${item.name}`));
      onCancelled?.();
    } catch (e) {
      setCancelling(false);
      setArm(null);
      onNotice?.(err('取消子任务失败: ' + ((e && e.message) || 'subagent 已结束或已取消')));
    }
  };

  const usageText = usageTextOf(item.usage);
  const preview = summaryTextOf(item.summary);
  const canAppend = Boolean(canEdit && item.status !== 'running' && item.summary.trim() && onAppend);
  const canView = Boolean(item.childSessionId || (item.events && item.events.length > 0));

  return (
    <div
      className="oc-subtask-card"
      data-task-id={item.id}
      style={{
        border: '1px solid var(--oc-border)',
        borderRadius: 8,
        padding: '10px 12px',
        display: 'flex',
        flexDirection: 'column',
        gap: 6,
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
        <Space size={6} wrap>
          <Text strong style={{ fontFamily: MONO_VAR }}>🤖 {item.name}</Text>
          {item.kind && item.kind !== item.name ? <Tag style={{ marginInlineEnd: 0 }}>{item.kind}</Tag> : null}
          <Tag color={statusColorOf(item.status)} style={{ marginInlineEnd: 0 }}>{item.status}</Tag>
        </Space>
        <Space size={6} style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
          {usageText ? <Text type="secondary">{usageText}</Text> : null}
          {item.durationMs > 0 ? <Text type="secondary">{item.durationText}</Text> : null}
        </Space>
      </div>

      {item.prompt ? (
        <Text type="secondary" ellipsis={{ tooltip: item.prompt }} style={{ fontSize: 12 }}>
          任务：{item.prompt}
        </Text>
      ) : null}

      {preview ? (
        <Paragraph style={{ fontSize: 12, margin: 0, whiteSpace: 'pre-wrap' }}>
          {preview}
        </Paragraph>
      ) : null}

      <Space size={6} wrap>
        {canView ? (
          <Button size="small" type={item.status === 'running' ? 'primary' : 'default'} onClick={() => onView(item)}>
            {item.status === 'running' ? '查看 / 转向' : '查看详情'}
          </Button>
        ) : null}
        {item.status === 'running' && canEdit ? (
          <EditButton
            size="small"
            danger
            loading={cancelling}
            onClick={handleCancelClick}
          >
            {arm ? '再次点击确认取消' : '取消子任务'}
          </EditButton>
        ) : null}
        {canAppend ? (
          <EditButton
            size="small"
            onClick={() => {
              const snippet = formatSubtaskSummaryAppend(item);
              if (snippet) {
                onAppend(snippet);
                onNotice?.(ok(`已将子任务 ${item.name} 摘要追加到输入框`));
              }
            }}
          >
            追加摘要
          </EditButton>
        ) : null}
      </Space>
    </div>
  );
}

export function SubtasksDrawer({
  open,
  sessionId,
  liveTurns = [],
  onClose,
  onNotice,
  onAppendSummary,
}) {
  const canEdit = useCanEdit();
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const [records, setRecords] = useState([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [viewTaskId, setViewTaskId] = useState(null);

  const loadTasks = useCallback(async () => {
    if (!sessionId) {
      setRecords([]);
      setError('');
      return;
    }
    setLoading(true);
    setError('');
    try {
      const res = await apiGet('/api/sessions/' + encodeURIComponent(sessionId) + '/subagents');
      setRecords((res && Array.isArray(res.tasks)) ? res.tasks : []);
    } catch (e) {
      setError((e && e.message) || '读取子任务列表失败');
    } finally {
      setLoading(false);
    }
  }, [sessionId]);

  useEffect(() => {
    if (!open) {
      setViewTaskId(null);
      return;
    }
    loadTasks();
  }, [open, loadTasks]);

  const items = mergeSubtasks(records, liveTurns);
  const runningCount = items.filter((item) => item.status === 'running').length;
  const activeItem = viewTaskId ? items.find((item) => item.id === viewTaskId) || null : null;

  return (
    <>
      <Drawer
        rootClassName={narrow ? 'oc-chat-bottom-sheet' : undefined}
        title={`子任务管理（${items.length}${runningCount > 0 ? ` · ${runningCount} 运行中` : ''}）`}
        placement={narrow ? 'bottom' : 'right'}
        size={narrow ? '80dvh' : 'min(92vw, 520px)'}
        open={open}
        onClose={onClose}
        destroyOnHidden
        extra={<Button size="small" onClick={loadTasks} loading={loading}>刷新</Button>}
      >
        <Spin spinning={loading}>
          <Space orientation="vertical" size={10} style={{ width: '100%' }}>
            {error ? (
              <Alert
                type="error"
                showIcon
                title={error}
                action={<Button size="small" onClick={loadTasks}>重试</Button>}
              />
            ) : items.length === 0 ? (
              <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="当前会话暂无子任务" />
            ) : (
              items.map((item) => (
                <SubtaskRow
                  key={item.id}
                  item={item}
                  sessionId={sessionId}
                  canEdit={canEdit}
                  onView={(row) => setViewTaskId(row.id)}
                  onAppend={onAppendSummary}
                  onCancelled={loadTasks}
                  onNotice={onNotice}
                />
              ))
            )}
          </Space>
        </Spin>
      </Drawer>

      <SubagentViewModal
        turn={subtaskToTurn(activeItem)}
        open={Boolean(activeItem)}
        sessionId={sessionId}
        onNotice={onNotice}
        onSteered={loadTasks}
        onClose={() => setViewTaskId(null)}
      />
    </>
  );
}

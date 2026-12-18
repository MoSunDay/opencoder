// chat/bgDrawer.jsx — /bg 会话级后台 Shell 管理抽屉（纯函数组件，无 class）。
//
// 对齐 TUI /bg 交互视图与 Web /subtasks（subtasksDrawer.jsx）：
//   - 桌面端右侧 Drawer，窄屏底部 oc-chat-bottom-sheet，移动端 0 横向溢出；
//   - 拉取 GET /api/sessions/:id/bg 并与实时 SSE bg_shell turns 合并展示；
//   - 展开「查看输出」按需拉取 GET /api/sessions/:id/bg/:bg_id/output（刷新 / 加载更多 / 复制）；
//   - 运行中任务对可写角色（useCanEdit()）提供双击确认终止（POST .../cancel），失败展示真实错误与重试。
import { useCallback, useEffect, useState } from 'react';
import { Alert, Button, Drawer, Empty, Space, Spin, Tag, Typography } from 'antd';
import { apiGet, apiPost } from '../api.js';
import { err, ok } from '../notice.js';
import { armTimeLeft, nextCancelClick } from '../subagentCancel.js';
import { MONO_VAR } from '../ui/mono.js';
import { EditButton, useCanEdit } from '../ui/permissions.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import {
  BG_OUTPUT_PAGE_LIMIT,
  mergeBgShells,
  mergeOutputPage,
} from './bgModel.js';

const { Paragraph, Text } = Typography;

function BgOutputViewer({ sessionId, bgId, onNotice }) {
  const [page, setPage] = useState(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');

  const fetchPage = useCallback(async (offset, append) => {
    if (!sessionId || !bgId) return;
    setLoading(true);
    setError('');
    try {
      const qs = `?offset=${encodeURIComponent(offset)}&limit=${BG_OUTPUT_PAGE_LIMIT}`;
      const res = await apiGet(
        '/api/sessions/' + encodeURIComponent(sessionId)
        + '/bg/' + encodeURIComponent(bgId) + '/output' + qs,
      );
      setPage((prev) => mergeOutputPage(append ? prev : null, res || {}));
    } catch (e) {
      setError((e && e.message) || '读取后台输出失败');
    } finally {
      setLoading(false);
    }
  }, [sessionId, bgId]);

  useEffect(() => {
    fetchPage(1, false);
  }, [fetchPage]);

  const handleCopy = async () => {
    const text = page?.content || '';
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        await navigator.clipboard.writeText(text);
        onNotice?.(ok(`已复制 ${bgId} 输出`));
      } else {
        onNotice?.(err('当前浏览器环境不支持剪贴板复制'));
      }
    } catch (e) {
      onNotice?.(err('复制输出失败: ' + ((e && e.message) || '权限受限')));
    }
  };

  return (
    <div
      className="oc-bg-output-panel"
      data-bg-output={bgId}
      style={{ marginTop: 4, borderTop: '1px dashed var(--oc-border)', paddingTop: 8, display: 'flex', flexDirection: 'column', gap: 6, minWidth: 0 }}
    >
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6, flexWrap: 'wrap' }}>
        <Text type="secondary" style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
          {page ? `共 ${page.totalLines} 行（已载入 ${page.loadedLines} 行）` : '正在加载输出…'}
        </Text>
        <Space size={6} wrap>
          <Button size="small" onClick={() => fetchPage(1, false)} loading={loading}>
            刷新输出
          </Button>
          {page?.hasMore ? (
            <Button
              size="small"
              onClick={() => fetchPage(page.nextOffset, true)}
              loading={loading}
            >
              加载更多
            </Button>
          ) : null}
          <Button size="small" onClick={handleCopy} disabled={!page || !page.content}>
            复制
          </Button>
        </Space>
      </div>

      {error ? (
        <Alert
          type="error"
          showIcon
          title={error}
          action={<Button size="small" onClick={() => fetchPage(1, false)}>重试</Button>}
        />
      ) : (
        <Spin spinning={loading && !page}>
          <pre
            style={{
              margin: 0,
              padding: '8px 10px',
              borderRadius: 6,
              background: 'var(--oc-code-bg, rgba(127, 127, 127, 0.08))',
              fontFamily: MONO_VAR,
              fontSize: 12,
              lineHeight: 1.45,
              maxHeight: 260,
              overflow: 'auto',
              whiteSpace: 'pre-wrap',
              wordBreak: 'break-word',
              overflowWrap: 'anywhere',
            }}
          >
            {page && page.content ? page.content : (loading ? '加载中…' : '（暂无输出）')}
          </pre>
        </Spin>
      )}
    </div>
  );
}

function BgShellRow({
  item,
  sessionId,
  canEdit,
  expanded,
  onToggleOutput,
  onCancelled,
  onNotice,
}) {
  const [arm, setArm] = useState(null);
  const [cancelling, setCancelling] = useState(false);
  const [cancelError, setCancelError] = useState('');

  useEffect(() => {
    if (!arm) return undefined;
    const timer = setTimeout(() => setArm((a) => (a === arm ? null : a)), armTimeLeft(arm, Date.now()));
    return () => clearTimeout(timer);
  }, [arm]);

  const executeCancel = useCallback(async () => {
    if (cancelling || !sessionId) return;
    setCancelling(true);
    setCancelError('');
    try {
      await apiPost(
        '/api/sessions/' + encodeURIComponent(sessionId)
        + '/bg/' + encodeURIComponent(item.id) + '/cancel',
        {},
      );
      setArm(null);
      onNotice?.(ok(`已终止后台 Shell ${item.id}`));
      onCancelled?.();
    } catch (e) {
      const msg = (e && e.message) || '后台 Shell 已结束或无法终止';
      setCancelError(msg);
      setArm(null);
      onNotice?.(err('终止后台 Shell 失败: ' + msg));
    } finally {
      setCancelling(false);
    }
  }, [cancelling, sessionId, item.id, onCancelled, onNotice]);

  const handleCancelClick = () => {
    const { arm: nextArm, fire } = nextCancelClick(arm, item.id, Date.now());
    setArm(nextArm);
    if (fire) executeCancel();
  };

  return (
    <div
      className="oc-bg-shell-card"
      data-bg-id={item.id}
      style={{ border: '1px solid var(--oc-border)', borderRadius: 8, padding: '10px 12px', display: 'flex', flexDirection: 'column', gap: 6, minWidth: 0 }}
    >
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
        <Space size={6} wrap>
          <Text strong style={{ fontFamily: MONO_VAR }}>{item.id}</Text>
          <Tag color={item.statusColor} style={{ marginInlineEnd: 0 }}>{item.statusLabel}</Tag>
        </Space>
        <Space size={8} style={{ fontFamily: MONO_VAR, fontSize: 12 }}>
          {item.durationMs > 0 ? <Text type="secondary">{item.durationText}</Text> : null}
          {item.outputBytes > 0 ? <Text type="secondary">{item.bytesText}</Text> : null}
        </Space>
      </div>

      {item.command ? (
        <Text
          style={{
            fontFamily: MONO_VAR,
            fontSize: 12,
            overflowWrap: 'anywhere',
            wordBreak: 'break-word',
          }}
        >
          $ {item.command}
        </Text>
      ) : null}

      {item.summary ? (
        <Paragraph style={{ fontSize: 12, margin: 0, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
          {item.summary}
        </Paragraph>
      ) : null}

      <Space size={6} wrap>
        <Button
          size="small"
          type={expanded ? 'primary' : 'default'}
          onClick={() => onToggleOutput(item.id)}
        >
          {expanded ? '收起输出' : '查看输出'}
        </Button>
        {item.status === 'running' && canEdit ? (
          <EditButton
            size="small"
            danger
            loading={cancelling}
            onClick={handleCancelClick}
          >
            {arm ? '再次点击确认终止' : '终止'}
          </EditButton>
        ) : null}
      </Space>

      {cancelError ? (
        <Alert
          type="error"
          showIcon
          title={cancelError}
          action={<Button size="small" onClick={executeCancel} loading={cancelling}>重试</Button>}
        />
      ) : null}

      {expanded ? (
        <BgOutputViewer sessionId={sessionId} bgId={item.id} onNotice={onNotice} />
      ) : null}
    </div>
  );
}

export function BgDrawer({
  open,
  sessionId,
  liveTurns = [],
  onClose,
  onNotice,
}) {
  const canEdit = useCanEdit();
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const [records, setRecords] = useState([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [expandedId, setExpandedId] = useState(null);

  const loadShells = useCallback(async () => {
    if (!sessionId) {
      setRecords([]);
      setError('');
      return;
    }
    setLoading(true);
    setError('');
    try {
      const res = await apiGet('/api/sessions/' + encodeURIComponent(sessionId) + '/bg');
      setRecords((res && Array.isArray(res.shells)) ? res.shells : []);
    } catch (e) {
      setError((e && e.message) || '读取后台 Shell 列表失败');
    } finally {
      setLoading(false);
    }
  }, [sessionId]);

  useEffect(() => {
    if (!open) {
      setExpandedId(null);
      return;
    }
    loadShells();
  }, [open, loadShells]);

  const items = mergeBgShells(records, liveTurns);
  const runningCount = items.filter((item) => item.status === 'running').length;

  return (
    <Drawer
      rootClassName={narrow ? 'oc-chat-bottom-sheet' : undefined}
      title={`后台 Shell（${items.length}${runningCount > 0 ? ` · ${runningCount} 运行中` : ''}）`}
      placement={narrow ? 'bottom' : 'right'}
      size={narrow ? '80dvh' : 'min(92vw, 560px)'}
      open={open}
      onClose={onClose}
      destroyOnHidden
      extra={<Button size="small" onClick={loadShells} loading={loading}>刷新</Button>}
    >
      <Spin spinning={loading}>
        <Space orientation="vertical" size={10} style={{ width: '100%' }}>
          {error ? (
            <Alert
              type="error"
              showIcon
              title={error}
              action={<Button size="small" onClick={loadShells}>重试</Button>}
            />
          ) : items.length === 0 ? (
            <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="当前会话暂无后台 Shell" />
          ) : (
            items.map((item) => (
              <BgShellRow
                key={item.id}
                item={item}
                sessionId={sessionId}
                canEdit={canEdit}
                expanded={expandedId === item.id}
                onToggleOutput={(id) => setExpandedId((cur) => (cur === id ? null : id))}
                onCancelled={loadShells}
                onNotice={onNotice}
              />
            ))
          )}
        </Space>
      </Spin>
    </Drawer>
  );
}

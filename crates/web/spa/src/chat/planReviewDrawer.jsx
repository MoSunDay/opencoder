// chat/planReviewDrawer.jsx — Plan 计划与工作区修改轻量审阅抽屉（纯函数组件，无 class）。
//
// 桌面（≥768px）：右侧 Drawer；移动端（≤767px）：底部 Bottom Sheet (`78dvh`)。
// 提供三项只读审阅视图：
//   1. Plan 计划（GFM Markdown 安全渲染）；
//   2. 修改摘要（按文件路径折叠工具修改记录，支持按需只读预览源码与插入路径）；
//   3. 工作区文件（搜索节点文件索引、只读预览、一键插入路径）。
// 底部提供「确认计划并清空上下文执行」（武装 `/act_clear_context`）。
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Alert, Button, Collapse, Drawer, Empty, Input, Space, Spin, Tabs, Tag, Typography } from 'antd';
import { apiGet } from '../api.js';
import { Markdown } from '../project/markdown.jsx';
import { MONO_VAR } from '../ui/mono.js';
import { useCanEdit } from '../ui/permissions.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import {
  extractPlanText,
  extractToolChanges,
  planClearActionState,
  workspaceFileEndpoint,
} from './planReviewModel.js';

const { Text } = Typography;

export function PlanReviewDrawer({
  open,
  nodeId,
  sessionId,
  sessionAgent,
  busy = false,
  liveSubagents = 0,
  turns = [],
  workspaceFiles = [],
  onClose,
  onInsertPath,
  onConfirmPlanClear,
}) {
  const canEdit = useCanEdit();
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const [tab, setTab] = useState('plan');
  const [fileQuery, setFileQuery] = useState('');

  const [previewPath, setPreviewPath] = useState('');
  const [previewContent, setPreviewContent] = useState('');
  const [previewTruncated, setPreviewTruncated] = useState(false);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState('');
  const previewReqRef = useRef(0);

  const planText = useMemo(() => (open ? extractPlanText(turns) : ''), [open, turns]);
  const changes = useMemo(() => (open ? extractToolChanges(turns) : []), [open, turns]);
  const clearState = planClearActionState({
    sessionAgent,
    busy,
    liveSubagents,
    hasSession: Boolean(sessionId),
    canEdit,
  });

  useEffect(() => {
    if (!open) {
      previewReqRef.current += 1;
      return;
    }
    setTab(planText ? 'plan' : (changes.length ? 'changes' : 'files'));
    setPreviewPath('');
    setPreviewContent('');
    setPreviewError('');
    setPreviewTruncated(false);
    setFileQuery('');
  }, [open, nodeId]);

  const loadPreview = useCallback(async (path) => {
    if (!path) return;
    const reqId = ++previewReqRef.current;
    setPreviewPath(path);
    setPreviewLoading(true);
    setPreviewError('');
    setPreviewContent('');
    setPreviewTruncated(false);
    try {
      const res = await apiGet(workspaceFileEndpoint(nodeId, path));
      if (previewReqRef.current !== reqId) return;
      setPreviewContent(typeof (res && res.content) === 'string' ? res.content : '');
      setPreviewTruncated(Boolean(res && res.truncated));
    } catch (e) {
      if (previewReqRef.current !== reqId) return;
      setPreviewError((e && e.message) || '读取工作区文件失败');
    } finally {
      if (previewReqRef.current === reqId) setPreviewLoading(false);
    }
  }, [nodeId]);

  const filteredFiles = useMemo(() => {
    const q = fileQuery.trim().toLowerCase();
    const list = Array.isArray(workspaceFiles) ? workspaceFiles : [];
    const matched = q ? list.filter((p) => p.toLowerCase().includes(q)) : list;
    return matched.slice(0, 120);
  }, [workspaceFiles, fileQuery]);

  const previewCard = previewPath ? (
    <div style={{ marginTop: 12, border: '1px solid var(--oc-border)', borderRadius: 8, padding: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, marginBottom: 8, flexWrap: 'wrap' }}>
        <Space size={6} wrap>
          <Text strong style={{ fontFamily: MONO_VAR, fontSize: 12 }}>{previewPath}</Text>
          {previewTruncated ? <Tag color="gold" style={{ marginInlineEnd: 0 }}>已截断</Tag> : null}
        </Space>
        <Space size={6}>
          {onInsertPath ? (
            <Button size="small" onClick={() => onInsertPath(previewPath)}>插入路径</Button>
          ) : null}
          <Button size="small" onClick={() => setPreviewPath('')}>关闭预览</Button>
        </Space>
      </div>
      <Spin spinning={previewLoading}>
        {previewError ? (
          <Alert
            type="error"
            showIcon
            title={previewError}
            action={<Button size="small" onClick={() => loadPreview(previewPath)}>重试</Button>}
          />
        ) : (
          <pre
            style={{
              margin: 0,
              maxHeight: 260,
              overflow: 'auto',
              fontFamily: MONO_VAR,
              fontSize: 12,
              lineHeight: 1.5,
              padding: 8,
              borderRadius: 6,
              background: 'var(--oc-fill-subtle, rgba(0,0,0,0.03))',
            }}
          >
            {previewContent || '（空文件）'}
          </pre>
        )}
      </Spin>
    </div>
  ) : null;

  const planTab = planText ? (
    <div style={{ maxHeight: narrow ? '45dvh' : '62vh', overflow: 'auto', paddingRight: 4 }}>
      <Markdown text={planText} />
    </div>
  ) : (
    <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="当前会话尚未产出 Plan / 助手计划正文" />
  );

  const changesTab = changes.length ? (
    <Collapse
      size="small"
      items={changes.map((item) => ({
        key: item.path,
        label: (
          <Space size={6} wrap>
            <Text strong style={{ fontFamily: MONO_VAR, fontSize: 12 }}>{item.path}</Text>
            {item.actions.map((act) => (
              <Tag key={act} color={act.includes('delete') || act.includes('remove') ? 'red' : 'blue'} style={{ marginInlineEnd: 0 }}>
                {act}
              </Tag>
            ))}
            <Tag style={{ marginInlineEnd: 0 }}>×{item.count}</Tag>
            {item.hasError ? <Tag color="error" style={{ marginInlineEnd: 0 }}>异常</Tag> : null}
          </Space>
        ),
        children: (
          <Space orientation="vertical" size={8} style={{ width: '100%' }}>
            {item.latestSummary ? (
              <Text type="secondary" style={{ fontFamily: MONO_VAR, fontSize: 12, whiteSpace: 'pre-wrap' }}>
                {item.latestSummary}
              </Text>
            ) : (
              <Text type="secondary" style={{ fontSize: 12 }}>无工具输出摘要</Text>
            )}
            <Space size={8}>
              <Button size="small" onClick={() => loadPreview(item.path)}>预览文件</Button>
              {onInsertPath ? (
                <Button size="small" type="primary" onClick={() => onInsertPath(item.path)}>插入路径</Button>
              ) : null}
            </Space>
          </Space>
        ),
      }))}
    />
  ) : (
    <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="当前会话暂无工具修改文件记录" />
  );

  const filesTab = (
    <Space orientation="vertical" size={8} style={{ width: '100%' }}>
      <Input
        aria-label="搜索工作区文件"
        size="small"
        allowClear
        value={fileQuery}
        placeholder="输入路径关键字过滤（或在输入框输入 # 补全）…"
        onChange={(e) => setFileQuery(e.target.value)}
      />
      {filteredFiles.length === 0 ? (
        <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={workspaceFiles.length ? '无匹配的工作区文件' : '当前节点暂无工作区文件索引'} />
      ) : (
        <div style={{ maxHeight: 280, overflow: 'auto', display: 'flex', flexDirection: 'column', gap: 6 }}>
          {filteredFiles.map((filePath) => (
            <div
              key={filePath}
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 8,
                border: '1px solid var(--oc-border)',
                borderRadius: 6,
                padding: '6px 8px',
              }}
            >
              <Text style={{ fontFamily: MONO_VAR, fontSize: 12, wordBreak: 'break-all' }}>{filePath}</Text>
              <Space size={6} style={{ flexShrink: 0 }}>
                <Button size="small" onClick={() => loadPreview(filePath)}>预览</Button>
                {onInsertPath ? (
                  <Button size="small" type="primary" onClick={() => onInsertPath(filePath)}>插入</Button>
                ) : null}
              </Space>
            </div>
          ))}
        </div>
      )}
    </Space>
  );

  return (
    <Drawer
      rootClassName={narrow ? 'oc-chat-bottom-sheet' : undefined}
      title="Plan 与工作区审阅"
      placement={narrow ? 'bottom' : 'right'}
      size={narrow ? '78dvh' : 'min(92vw, 560px)'}
      open={open}
      onClose={onClose}
      destroyOnHidden
      footer={(
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          {!clearState.allowed && clearState.reason ? (
            <Text type="secondary" style={{ fontSize: 12 }}>{clearState.reason}</Text>
          ) : null}
          <Button
            type="primary"
            block
            disabled={!clearState.allowed}
            onClick={() => {
              onClose?.();
              onConfirmPlanClear?.();
            }}
          >
            确认计划并清空上下文执行
          </Button>
        </div>
      )}
    >
      <Tabs
        activeKey={tab}
        onChange={setTab}
        items={[
          { key: 'plan', label: 'Plan 计划', children: planTab },
          { key: 'changes', label: `修改摘要 (${changes.length})`, children: changesTab },
          { key: 'files', label: `工作区文件 (${workspaceFiles.length})`, children: filesTab },
        ]}
      />
      {previewCard}
    </Drawer>
  );
}

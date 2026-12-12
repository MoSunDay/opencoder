// chat/promoteTodoSheet.jsx — 将当前需求草稿或会话内容一键沉淀为项目 TODO，并支持复制直达深链（纯函数，无 class）。
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Alert, Button, Input, Select, Space, Spin, Typography } from 'antd';
import { apiGet, apiPost } from '../api.js';
import { err, ok } from '../notice.js';
import { useShellNav } from '../shell/shellNavContext.jsx';
import { EditButton, useCanEdit } from '../ui/permissions.jsx';
import { ResponsiveSheet } from '../ui/responsiveSheet.jsx';
import { buildChatDeepLink } from './chatDeepLink.js';

const { Text } = Typography;

export function deriveTodoDefaults(draftText = '', turns = []) {
  const cleanDraft = String(draftText || '').trim();
  let source = cleanDraft;
  if (!source && Array.isArray(turns)) {
    for (let i = turns.length - 1; i >= 0; i -= 1) {
      const t = turns[i];
      if (t && t.kind === 'text' && typeof t.text === 'string' && t.text.trim()) {
        source = t.text.trim();
        break;
      }
    }
  }
  const firstLine = source.split(/\r?\n/).map((s) => s.replace(/^#+\s*/, '').trim()).find(Boolean) || '';
  return {
    title: firstLine.slice(0, 72),
    draft: source,
  };
}

export function PromoteTodoSheet({
  open,
  nodeId,
  modeKind = 'operator',
  sessionAgent = 'act',
  draftText = '',
  turns = [],
  onClose,
  onNotice,
  onCreatedTodo,
}) {
  const canEdit = useCanEdit();
  const shellNav = useShellNav();
  const [goals, setGoals] = useState([]);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState('');
  const [goalId, setGoalId] = useState(null);
  const [initiativeId, setInitiativeId] = useState(null);
  const [title, setTitle] = useState('');
  const [draft, setDraft] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState('');
  const [created, setCreated] = useState(null);
  const reqRef = useRef(0);

  const loadOverview = useCallback(async () => {
    const id = ++reqRef.current;
    setLoading(true);
    setLoadError('');
    try {
      const res = await apiGet('/api/project/overview');
      if (reqRef.current !== id) return;
      const list = Array.isArray(res && res.goals) ? res.goals : [];
      setGoals(list);
      if (list.length > 0) {
        setGoalId((prev) => (prev && list.some((g) => g.id === prev) ? prev : list[0].id));
      }
    } catch (e) {
      if (reqRef.current !== id) return;
      setGoals([]);
      setLoadError((e && e.message) || '读取项目列表失败');
    } finally {
      if (reqRef.current === id) setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open) {
      reqRef.current += 1;
      return;
    }
    const defaults = deriveTodoDefaults(draftText, turns);
    setTitle(defaults.title);
    setDraft(defaults.draft);
    setSubmitError('');
    setCreated(null);
    loadOverview();
  }, [open]);

  const activeGoal = useMemo(() => goals.find((g) => g.id === goalId) || null, [goals, goalId]);
  const initiatives = useMemo(
    () => (activeGoal && Array.isArray(activeGoal.initiatives) ? activeGoal.initiatives : []),
    [activeGoal],
  );

  useEffect(() => {
    if (!initiatives.length) {
      setInitiativeId(null);
      return;
    }
    setInitiativeId((prev) => (prev && initiatives.some((i) => i.id === prev) ? prev : initiatives[0].id));
  }, [initiatives]);

  const deepLink = useMemo(() => {
    if (typeof window === 'undefined') return buildChatDeepLink({ nodeId, modeKind, isNew: true });
    return buildChatDeepLink({
      origin: window.location.origin,
      pathname: window.location.pathname,
      nodeId,
      modeKind,
      isNew: true,
    });
  }, [nodeId, modeKind]);

  const copyLink = async () => {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(deepLink);
        onNotice?.(ok('已复制直达提需求深链'));
      } else {
        onNotice?.(ok(`直达深链：${deepLink}`));
      }
    } catch {
      onNotice?.(ok(`直达深链：${deepLink}`));
    }
  };

  const handleSubmit = async () => {
    const cleanTitle = title.trim();
    if (!cleanTitle || submitting || !canEdit) return;
    setSubmitting(true);
    setSubmitError('');
    try {
      const todo = await apiPost('/api/project/todos', {
        title: cleanTitle,
        draft: draft.trim(),
        initiative_id: initiativeId || null,
        agent: sessionAgent === 'plan' ? 'plan' : 'act',
      });
      setCreated(todo || { title: cleanTitle });
      onNotice?.(ok(`已沉淀为项目 TODO：${cleanTitle}`));
      onCreatedTodo?.(todo);
    } catch (e) {
      const msg = (e && e.message) || '创建 TODO 失败';
      setSubmitError(msg);
      onNotice?.(err('沉淀 TODO 失败: ' + msg));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <ResponsiveSheet
      open={open}
      title="沉淀为项目 TODO"
      onClose={onClose}
      footer={(
        <Space style={{ width: '100%', justifyContent: 'space-between', flexWrap: 'wrap' }}>
          <Button onClick={copyLink}>复制直达深链</Button>
          <Space>
            <Button onClick={onClose}>关闭</Button>
            <EditButton
              type="primary"
              loading={submitting}
              disabled={!title.trim() || submitting}
              onClick={handleSubmit}
            >
              创建 TODO
            </EditButton>
          </Space>
        </Space>
      )}
    >
      <Spin spinning={loading}>
        <Space orientation="vertical" size={10} style={{ width: '100%' }}>
          {loadError ? (
            <Alert
              type="error"
              showIcon
              title={loadError}
              action={<Button size="small" onClick={loadOverview}>重试</Button>}
            />
          ) : null}
          {submitError ? <Alert type="error" showIcon title={submitError} /> : null}
          {created ? (
            <Alert
              type="success"
              showIcon
              title={`TODO 已创建${created.id ? ` (${created.id})` : ''}`}
              action={shellNav?.onNavigate ? (
                <Button size="small" onClick={() => { onClose?.(); shellNav.onNavigate('project'); }}>
                  查看看板
                </Button>
              ) : null}
            />
          ) : null}

          <div>
            <Text type="secondary" style={{ fontSize: 12 }}>目标项目（可选，留空进入 Backlog）</Text>
            <Select
              aria-label="目标项目"
              allowClear
              placeholder="选择项目（可选）"
              value={goalId}
              options={goals.map((g) => ({ value: g.id, label: g.title }))}
              onChange={(v) => setGoalId(v || null)}
              style={{ width: '100%', marginTop: 4 }}
            />
          </div>

          {initiatives.length > 0 ? (
            <div>
              <Text type="secondary" style={{ fontSize: 12 }}>目标子项</Text>
              <Select
                aria-label="目标子项"
                allowClear
                placeholder="选择子项（可选）"
                value={initiativeId}
                options={initiatives.map((i) => ({ value: i.id, label: i.title }))}
                onChange={(v) => setInitiativeId(v || null)}
                style={{ width: '100%', marginTop: 4 }}
              />
            </div>
          ) : null}

          <div>
            <Text type="secondary" style={{ fontSize: 12 }}>TODO 标题</Text>
            <Input
              aria-label="TODO 标题"
              value={title}
              placeholder="输入简洁明确的需求标题"
              onChange={(e) => setTitle(e.target.value)}
              style={{ marginTop: 4 }}
            />
          </div>

          <div>
            <Text type="secondary" style={{ fontSize: 12 }}>需求描述（Markdown）</Text>
            <Input.TextArea
              aria-label="TODO 需求描述"
              value={draft}
              rows={4}
              placeholder="补充背景、验收标准或上下文…"
              onChange={(e) => setDraft(e.target.value)}
              style={{ marginTop: 4 }}
            />
          </div>
        </Space>
      </Spin>
    </ResponsiveSheet>
  );
}

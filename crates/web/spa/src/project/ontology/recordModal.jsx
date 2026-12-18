import { Alert, Button, Form, Input, Modal, Segmented, Select, Space, Tag, Typography } from 'antd';
import { useEffect, useMemo, useRef, useState } from 'react';
import {
  fetchOntologyCatalogChoices,
  preflightOntologyConflicts,
  recordScopeOntologyChanges,
} from './api.js';
import {
  CHANGE_ACTION_OPTIONS,
  buildCatalogSelectOptions,
  conflictKindMeta,
  conflictScopeMeta,
  conflictSeverityMeta,
} from './model.js';

const TARGET_KIND_OPTIONS = [
  { value: 'entity', label: '实体' },
  { value: 'relationship', label: '关系' },
];

export function RecordOntologyChangeModal({
  open,
  collection,
  scopeId,
  scopeTitle,
  onCancel,
  onSaved,
}) {
  const [targetKind, setTargetKind] = useState('entity');
  const [selectedIds, setSelectedIds] = useState([]);
  const [action, setAction] = useState('update');
  const [note, setNote] = useState('');
  const [catalog, setCatalog] = useState(null);
  const [catalogLoading, setCatalogLoading] = useState(false);
  const [catalogError, setCatalogError] = useState('');
  const [preflight, setPreflight] = useState(null);
  const [preflightLoading, setPreflightLoading] = useState(false);
  const [preflightError, setPreflightError] = useState('');
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState('');
  const [reloadTick, setReloadTick] = useState(0);
  const abortRef = useRef(null);

  const scopeType = collection === 'goals' ? 'project' : 'initiative';

  useEffect(() => {
    if (!open) return undefined;
    setSelectedIds([]);
    setNote('');
    setAction('update');
    setTargetKind('entity');
    setPreflight(null);
    setPreflightError('');
    setSaveError('');
    return undefined;
  }, [open, scopeId]);

  useEffect(() => {
    if (!open) return undefined;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setCatalogLoading(true);
    setCatalogError('');
    fetchOntologyCatalogChoices('debug', { signal: controller.signal })
      .then((res) => {
        if (!controller.signal.aborted) setCatalog(res);
      })
      .catch((error) => {
        if (!controller.signal.aborted && error?.name !== 'AbortError') {
          setCatalogError(error?.message || '读取 Ontology 目录失败');
        }
      })
      .finally(() => {
        if (!controller.signal.aborted) setCatalogLoading(false);
      });
    return () => controller.abort();
  }, [open, reloadTick]);

  const { entityOptions, relationshipOptions } = useMemo(
    () => buildCatalogSelectOptions(catalog || {}),
    [catalog],
  );
  const activeOptions = targetKind === 'entity' ? entityOptions : relationshipOptions;

  const buildItems = () =>
    selectedIds.map((targetId) => ({
      target_kind: targetKind,
      target_id: targetId,
      action,
      note: note.trim(),
    }));

  const runPreflight = async () => {
    if (!selectedIds.length) {
      setPreflightError('请先选择至少一个实体或关系');
      return;
    }
    setPreflightLoading(true);
    setPreflightError('');
    try {
      const report = await preflightOntologyConflicts({
        env_key: 'debug',
        exclude_scope_type: scopeType,
        exclude_scope_id: scopeId,
        include_archived: false,
        include_adjacent: true,
        items: buildItems(),
      });
      setPreflight(report);
    } catch (error) {
      setPreflightError(error?.message || '冲突预检失败');
    } finally {
      setPreflightLoading(false);
    }
  };

  const handleSubmit = async () => {
    if (!selectedIds.length) {
      setSaveError('请先选择至少一个实体或关系');
      return;
    }
    setSaving(true);
    setSaveError('');
    try {
      const report = await recordScopeOntologyChanges(collection, scopeId, {
        env_key: 'debug',
        replace: false,
        items: buildItems(),
      });
      await onSaved?.(report);
    } catch (error) {
      setSaveError(error?.message || '录入 Ontology 变更失败');
    } finally {
      setSaving(false);
    }
  };

  const conflicts = Array.isArray(preflight?.conflicts) ? preflight.conflicts : [];

  return (
    <Modal
      open={open}
      title={`录入 Ontology 变更 · ${scopeTitle || scopeId || ''}`}
      onCancel={saving ? undefined : onCancel}
      width={680}
      destroyOnHidden
      footer={[
        <Button key="cancel" disabled={saving} onClick={onCancel}>
          取消
        </Button>,
        <Button
          key="preflight"
          loading={preflightLoading}
          disabled={saving || !selectedIds.length}
          onClick={runPreflight}
        >
          预检冲突
        </Button>,
        <Button
          key="submit"
          type="primary"
          loading={saving}
          disabled={!selectedIds.length}
          onClick={handleSubmit}
        >
          确认录入
        </Button>,
      ]}
    >
      <Space orientation="vertical" size={12} style={{ width: '100%' }}>
        {catalogError && (
          <Alert
            type="error"
            showIcon
            title={catalogError}
            action={
              <Button size="small" onClick={() => setReloadTick((n) => n + 1)}>
                重试
              </Button>
            }
          />
        )}
        {saveError && <Alert type="error" showIcon title={saveError} />}
        <Form layout="vertical" component="div">
          <Form.Item label="对象类型">
            <Segmented
              aria-label="变更对象类型"
              value={targetKind}
              options={TARGET_KIND_OPTIONS}
              onChange={(next) => {
                setTargetKind(next);
                setSelectedIds([]);
                setPreflight(null);
              }}
            />
          </Form.Item>
          <Form.Item label={targetKind === 'entity' ? '选择 Ontology 实体' : '选择 Ontology 关系'}>
            <Select
              mode="multiple"
              showSearch
              allowClear
              loading={catalogLoading}
              style={{ width: '100%' }}
              aria-label={targetKind === 'entity' ? '选择 Ontology 实体' : '选择 Ontology 关系'}
              placeholder={targetKind === 'entity' ? '按名称或类型检索实体' : '按关系类型或源/目标实体检索'}
              value={selectedIds}
              onChange={(vals) => {
                setSelectedIds(vals);
                setPreflight(null);
                setSaveError('');
                setPreflightError('');
              }}
              options={activeOptions}
              filterOption={(input, option) =>
                String(option?.searchText || option?.label || '')
                  .toLowerCase()
                  .includes(String(input || '').trim().toLowerCase())
              }
            />
          </Form.Item>
          <Form.Item label="变更动作">
            <Segmented
              aria-label="变更动作"
              value={action}
              options={CHANGE_ACTION_OPTIONS}
              onChange={setAction}
            />
          </Form.Item>
          <Form.Item label="变更说明（可选）">
            <Input.TextArea
              rows={2}
              maxLength={2000}
              showCount
              placeholder="简要说明本次项目/子项对该实体或关系的改动意图"
              value={note}
              onChange={(e) => setNote(e.target.value)}
            />
          </Form.Item>
        </Form>
        {preflightError && <Alert type="error" showIcon title={preflightError} />}
        {preflight && (
          conflicts.length === 0 ? (
            <Alert type="success" showIcon title="冲突预检通过：与其他进行中项目/子项暂无冲突" />
          ) : (
            <div className="project-ontology-preflight-box" aria-label="预检冲突结果">
              <Alert
                type={preflight.summary?.high_conflicts > 0 ? 'error' : 'warning'}
                showIcon
                title={`预检发现 ${conflicts.length} 项潜在冲突（高冲突 ${preflight.summary?.high_conflicts || 0} / 端点耦合 ${preflight.summary?.medium_conflicts || 0} / 依赖波及 ${preflight.summary?.low_conflicts || 0}）`}
              />
              <div className="project-ontology-conflict-list">
                {conflicts.map((item) => {
                  const sev = conflictSeverityMeta(item.severity);
                  const kind = conflictKindMeta(item.kind);
                  const scope = conflictScopeMeta(item.relation_scope);
                  return (
                    <div key={item.id} className="project-ontology-conflict-item">
                      <Space size={4} wrap>
                        <Tag color={sev.color}>{sev.label}</Tag>
                        <Tag color={kind.color}>{kind.label}</Tag>
                        <Tag color={scope.color}>{scope.label}</Tag>
                        <Typography.Text strong>{item.summary}</Typography.Text>
                      </Space>
                      <Typography.Text type="secondary" className="project-ontology-conflict-meta">
                        冲突方：{item.remote?.scope_title || item.remote?.scope_id}
                        {item.remote?.goal_title && item.remote?.scope_type === 'initiative'
                          ? `（项目：${item.remote.goal_title}）`
                          : ''}
                      </Typography.Text>
                    </div>
                  );
                })}
              </div>
            </div>
          )
        )}
      </Space>
    </Modal>
  );
}

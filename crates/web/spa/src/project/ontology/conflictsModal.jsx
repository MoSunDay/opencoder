import { Alert, Button, Checkbox, Empty, Modal, Segmented, Space, Spin, Tag } from 'antd';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { fetchGlobalOntologyConflicts } from './api.js';
import { ConflictList } from './conflictList.jsx';
import { SEVERITY_FILTER_OPTIONS, filterConflictsBySeverity } from './model.js';

export function OntologyConflictsModal({ open, onClose, onOpenProject, onOpenInitiative }) {
  const [report, setReport] = useState(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [includeArchived, setIncludeArchived] = useState(false);
  const [includeAdjacent, setIncludeAdjacent] = useState(true);
  const [severity, setSeverity] = useState('all');
  const abortRef = useRef(null);

  const load = useCallback(async () => {
    if (!open) return;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setLoading(true);
    setError('');
    try {
      const data = await fetchGlobalOntologyConflicts({
        includeArchived,
        includeAdjacent,
        signal: controller.signal,
      });
      if (!controller.signal.aborted) setReport(data);
    } catch (failure) {
      if (!controller.signal.aborted && failure?.name !== 'AbortError') {
        setError(failure?.message || '读取全局 Ontology 冲突失败');
      }
    } finally {
      if (!controller.signal.aborted) setLoading(false);
    }
  }, [open, includeArchived, includeAdjacent]);

  useEffect(() => {
    load();
    return () => abortRef.current?.abort();
  }, [load]);

  const conflicts = useMemo(
    () => filterConflictsBySeverity(report?.conflicts, severity),
    [report?.conflicts, severity],
  );

  const jump = (side) => {
    onClose?.();
    if (side?.scope_type === 'project' && side.scope_id) onOpenProject?.(side.scope_id);
    if (side?.scope_type === 'initiative' && side.scope_id) onOpenInitiative?.(side.scope_id);
  };

  const summary = report?.summary;

  return (
    <Modal
      open={open}
      title="Ontology 变更冲突总览"
      onCancel={onClose}
      footer={<Button onClick={onClose}>关闭</Button>}
      width={820}
      destroyOnHidden
    >
      <Space orientation="vertical" size={12} style={{ width: '100%' }}>
        <div className="project-ontology-toolbar">
          <Space wrap size={8}>
            <Button size="small" loading={loading} onClick={load}>
              重新检查
            </Button>
            <Checkbox
              checked={includeAdjacent}
              onChange={(e) => setIncludeAdjacent(e.target.checked)}
            >
              包含相邻依赖波及
            </Checkbox>
            <Checkbox
              checked={includeArchived}
              onChange={(e) => setIncludeArchived(e.target.checked)}
            >
              包含已归档项目
            </Checkbox>
          </Space>
          <Segmented
            size="small"
            aria-label="全局冲突严重度筛选"
            value={severity}
            options={SEVERITY_FILTER_OPTIONS}
            onChange={setSeverity}
          />
        </div>

        {error && (
          <Alert
            type="error"
            showIcon
            title={error}
            action={
              <Button size="small" onClick={load}>
                重试
              </Button>
            }
          />
        )}

        {loading && !report ? (
          <div className="project-ontology-loading">
            <Spin />
          </div>
        ) : report ? (
          <>
            <Space wrap size={6}>
              <Tag>已录入项目 {summary?.recorded_projects || 0}</Tag>
              <Tag>已录入子项 {summary?.recorded_initiatives || 0}</Tag>
              <Tag>涉及实体 {summary?.total_entities || 0}</Tag>
              <Tag>涉及关系 {summary?.total_relationships || 0}</Tag>
              <Tag color={summary?.total_conflicts > 0 ? 'error' : 'success'}>
                冲突 {summary?.total_conflicts || 0}
              </Tag>
            </Space>
            {conflicts.length === 0 ? (
              <Empty
                description="当前筛选条件下未发现 Ontology 变更冲突"
                image={Empty.PRESENTED_IMAGE_SIMPLE}
              />
            ) : (
              <ConflictList conflicts={conflicts} showLocalScope onJump={jump} />
            )}
          </>
        ) : null}
      </Space>
    </Modal>
  );
}

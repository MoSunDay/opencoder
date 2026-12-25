import { Alert, Button, Checkbox, Empty, Segmented, Space, Spin, Tag, Typography } from 'antd';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { EditButton, useCanEdit } from '../../ui/permissions.jsx';
import { err, ok } from '../../notice.js';
import { deleteScopeOntologyChange, fetchScopeOntologyChanges, setScopeOntologyStatus } from './api.js';
import { ChangedEntitiesTable, ChangedRelationshipsTable } from './changeTables.jsx';
import { ConflictList } from './conflictList.jsx';
import {
  SEVERITY_FILTER_OPTIONS,
  filterConflictsBySeverity,
  normalizeScopeReport,
} from './model.js';
import { RecordOntologyChangeModal } from './recordModal.jsx';
import './ontology.css';

export function ProjectOntologyPanel({
  collection,
  scopeId,
  scopeTitle,
  active = true,
  onRefreshOverview,
  onNotice,
  onOpenProject,
  onOpenInitiative,
}) {
  const canEdit = useCanEdit();
  const [report, setReport] = useState(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [includeArchived, setIncludeArchived] = useState(false);
  const [includeAdjacent, setIncludeAdjacent] = useState(true);
  const [severityFilter, setSeverityFilter] = useState('all');
  const [recordOpen, setRecordOpen] = useState(false);
  const [deletingId, setDeletingId] = useState('');
  const [togglingSkip, setTogglingSkip] = useState(false);
  const requestSeq = useRef(0);
  const abortRef = useRef(null);

  const load = useCallback(async () => {
    if (!active || !scopeId) return;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    const seq = ++requestSeq.current;
    setLoading(true);
    setError('');
    try {
      const data = await fetchScopeOntologyChanges(collection, scopeId, {
        includeArchived,
        includeAdjacent,
        signal: controller.signal,
      });
      if (!controller.signal.aborted && requestSeq.current === seq) {
        setReport(normalizeScopeReport(data));
      }
    } catch (failure) {
      if (!controller.signal.aborted && failure?.name !== 'AbortError' && requestSeq.current === seq) {
        setError(failure?.message || '读取 Ontology 变更失败');
      }
    } finally {
      if (!controller.signal.aborted && requestSeq.current === seq) {
        setLoading(false);
      }
    }
  }, [active, collection, scopeId, includeArchived, includeAdjacent]);

  useEffect(() => {
    setReport(null);
    setError('');
    setSeverityFilter('all');
    setRecordOpen(false);
    setTogglingSkip(false);
  }, [collection, scopeId]);

  useEffect(() => {
    load();
    return () => abortRef.current?.abort();
  }, [load]);

  const handleDelete = async (changeId) => {
    setDeletingId(changeId);
    try {
      await deleteScopeOntologyChange(collection, scopeId, changeId);
      onNotice?.(ok('已移除 Ontology 变更记录'));
      await load();
      await onRefreshOverview?.();
    } catch (failure) {
      onNotice?.(err(failure?.message || '移除失败'));
    } finally {
      setDeletingId('');
    }
  };

  const handleToggleSkip = async (nextSkipped) => {
    if (togglingSkip) return;
    abortRef.current?.abort();
    const seq = ++requestSeq.current;
    setTogglingSkip(true);
    try {
      const updated = await setScopeOntologyStatus(collection, scopeId, { skipped: nextSkipped });
      if (requestSeq.current !== seq) return;
      if (updated && !includeArchived && includeAdjacent) {
        setReport(normalizeScopeReport(updated));
      } else {
        await load();
      }
      onNotice?.(ok(nextSkipped ? '已标记跳过 Ontology' : '已取消跳过 Ontology'));
      await onRefreshOverview?.();
    } catch (failure) {
      if (requestSeq.current === seq) {
        onNotice?.(err(failure?.message || '更新 Ontology 跳过状态失败'));
      }
    } finally {
      if (requestSeq.current === seq) {
        setTogglingSkip(false);
      }
    }
  };

  const handleSaved = async (savedReport) => {
    setRecordOpen(false);
    if (savedReport && !includeArchived && includeAdjacent) {
      setReport(normalizeScopeReport(savedReport));
    } else {
      await load();
    }
    onNotice?.(ok('Ontology 变更已录入'));
    await onRefreshOverview?.();
  };

  const handleJump = (side) => {
    if (side?.scope_type === 'project' && side.scope_id) onOpenProject?.(side.scope_id);
    if (side?.scope_type === 'initiative' && side.scope_id) onOpenInitiative?.(side.scope_id);
  };

  const visibleConflicts = useMemo(
    () => filterConflictsBySeverity(report?.conflicts, severityFilter),
    [report?.conflicts, severityFilter],
  );
  const summary = report?.summary;

  return (
    <div className="project-ontology-panel" aria-label="Ontology 变更与冲突检查面板">
      <div className="project-ontology-toolbar">
        <Space wrap size={8}>
          <EditButton type="primary" size="small" onClick={() => setRecordOpen(true)}>
            录入变更
          </EditButton>
          {report && !report.recorded && (
            <EditButton
              size="small"
              loading={togglingSkip}
              onClick={() => handleToggleSkip(!report.skipped)}
            >
              {report.skipped ? '取消跳过' : '跳过'}
            </EditButton>
          )}
          <Button size="small" loading={loading} onClick={load}>
            重新检查冲突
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
        {summary?.recorded ? (
          <Space wrap size={6}>
            <Tag>{summary.entity_count}实体</Tag>
            {summary.drifted_count > 0 && <Tag color="warning">版本漂移 {summary.drifted_count}</Tag>}
            {summary.missing_or_deleted_count > 0 && (
              <Tag color="error">失效引用 {summary.missing_or_deleted_count}</Tag>
            )}
          </Space>
        ) : report?.skipped ? (
          <Tag>已跳过</Tag>
        ) : null}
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
      ) : !error && report && !report.recorded && report.skipped ? (
        <Empty
          description={
            report.skip_note
              ? `已跳过 Ontology 录入（${report.skip_note}）`
              : '已跳过 Ontology 录入'
          }
          image={Empty.PRESENTED_IMAGE_SIMPLE}
        >
          <Space wrap>
            <EditButton loading={togglingSkip} onClick={() => handleToggleSkip(false)}>
              取消跳过
            </EditButton>
            <EditButton type="primary" onClick={() => setRecordOpen(true)}>
              录入 Ontology 变更
            </EditButton>
          </Space>
        </Empty>
      ) : !error && report && !report.recorded ? (
        <Empty description="尚未录入 Ontology 变更" image={Empty.PRESENTED_IMAGE_SIMPLE}>
          <Space wrap>
            <EditButton type="primary" onClick={() => setRecordOpen(true)}>
              录入 Ontology 变更
            </EditButton>
            <EditButton loading={togglingSkip} onClick={() => handleToggleSkip(true)}>
              跳过
            </EditButton>
          </Space>
        </Empty>
      ) : report ? (
        <Space orientation="vertical" size={16} style={{ width: '100%' }}>
          {!report.ontology_available && (
            <Alert
              type="info"
              showIcon
              title="当前 Server 未启用 Ontology 服务，仅展示直接重叠冲突"
            />
          )}

          <section aria-label="快速冲突检查">
            <div className="project-ontology-section-head">
              <Typography.Title level={5} style={{ margin: 0 }}>
                冲突检查
              </Typography.Title>
              {report.conflicts.length > 0 && (
                <Segmented
                  size="small"
                  aria-label="冲突严重度筛选"
                  value={severityFilter}
                  options={SEVERITY_FILTER_OPTIONS}
                  onChange={setSeverityFilter}
                />
              )}
            </div>
            {report.conflicts.length === 0 ? (
              <Alert
                type="success"
                showIcon
                title="快速冲突检查通过：未发现与其他进行中项目/子项的 Ontology 变更冲突"
              />
            ) : (
              <Space orientation="vertical" size={8} style={{ width: '100%' }}>
                <Alert
                  type={summary.high_conflict_count > 0 ? 'error' : 'warning'}
                  showIcon
                  title={`发现 ${summary.conflict_count} 项冲突（高冲突 ${summary.high_conflict_count} / 端点耦合 ${summary.medium_conflict_count} / 依赖波及 ${summary.low_conflict_count}）`}
                />
                <ConflictList conflicts={visibleConflicts} onJump={handleJump} />
              </Space>
            )}
          </section>

          <ChangedEntitiesTable
            entities={report.entities}
            collection={collection}
            canEdit={canEdit}
            deletingId={deletingId}
            onDelete={handleDelete}
            onOpenInitiative={onOpenInitiative}
          />
          <ChangedRelationshipsTable
            relationships={report.relationships}
            collection={collection}
            canEdit={canEdit}
            deletingId={deletingId}
            onDelete={handleDelete}
            onOpenInitiative={onOpenInitiative}
          />
        </Space>
      ) : null}

      <RecordOntologyChangeModal
        open={recordOpen}
        collection={collection}
        scopeId={scopeId}
        scopeTitle={scopeTitle}
        onCancel={() => setRecordOpen(false)}
        onSaved={handleSaved}
      />
    </div>
  );
}

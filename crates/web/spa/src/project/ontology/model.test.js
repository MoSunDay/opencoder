import { describe, expect, it } from 'vitest';
import {
  actionMeta,
  buildCatalogSelectOptions,
  conflictKindMeta,
  conflictScopeMeta,
  conflictSeverityMeta,
  countConflictingActiveScopes,
  filterConflictsBySeverity,
  normalizeScopeReport,
  normalizeSummary,
  ontologyHref,
  ontologySummarySearchText,
  resolvedStatusMeta,
} from './model.js';

describe('project ontology model helpers', () => {
  it('maps actions, conflict metadata, and resolved statuses with safe fallbacks', () => {
    expect(actionMeta('create')).toEqual({ label: '新增', color: 'success' });
    expect(actionMeta('update')).toEqual({ label: '修改', color: 'processing' });
    expect(actionMeta('delete')).toEqual({ label: '删除', color: 'error' });
    expect(actionMeta('custom').label).toBe('custom');

    expect(conflictKindMeta('entity_overlap').label).toBe('同实体冲突');
    expect(conflictKindMeta('relationship_overlap').label).toBe('同关系冲突');
    expect(conflictKindMeta('entity_relationship_coupling').label).toBe('端点耦合冲突');
    expect(conflictKindMeta('adjacent_dependency').label).toBe('相邻依赖波及');

    expect(conflictSeverityMeta('high').color).toBe('error');
    expect(conflictScopeMeta('intra_project').label).toBe('同项目子项间');
    expect(resolvedStatusMeta('deleted').label).toBe('本体已软删除');
    expect(resolvedStatusMeta('missing').label).toBe('本体不存在');
  });

  it('normalizes summary/report payloads and computes search text & active conflict counts', () => {
    expect(normalizeSummary(null)).toMatchObject({ recorded: false, skipped: false, entity_count: 0, has_conflicts: false });
    expect(normalizeSummary({ recorded: false, skipped: true })).toMatchObject({ recorded: false, skipped: true });
    expect(normalizeSummary({ recorded: true, skipped: true })).toMatchObject({ recorded: true, skipped: false });
    expect(ontologySummarySearchText({})).toBe('未录入');
    expect(ontologySummarySearchText({ ontology_summary: { recorded: false, skipped: true } })).toBe('已跳过');
    expect(
      ontologySummarySearchText({
        ontology_summary: { recorded: true, entity_count: 2, relationship_count: 1, has_conflicts: true, conflict_count: 3 },
      }),
    ).toBe('已录入 2实体 冲突 3');
    expect(
      ontologySummarySearchText({
        ontology_summary: { recorded: true, entity_count: 1, relationship_count: 0, has_conflicts: false, conflict_count: 0 },
      }),
    ).toBe('已录入 1实体 无冲突');

    const report = normalizeScopeReport({ entities: [{ change: { id: 'c1' } }] });
    expect(report.recorded).toBe(true);
    expect(report.skipped).toBe(false);
    expect(report.ontology_available).toBe(true);
    expect(report.relationships).toEqual([]);
    const skippedReport = normalizeScopeReport({ recorded: false, skipped: true, skip_note: '仅文档' });
    expect(skippedReport.skipped).toBe(true);
    expect(skippedReport.skip_note).toBe('仅文档');

    const overview = {
      goals: [
        { id: 'g1', status: 'active', ontology_summary: { has_conflicts: true } },
        { id: 'g2', status: 'archived', ontology_summary: { has_conflicts: true } },
        { id: 'g3', status: 'active', ontology_summary: { has_conflicts: false } },
      ],
      standalone_initiatives: [
        { id: 'i1', ontology_summary: { has_conflicts: true } },
      ],
    };
    expect(countConflictingActiveScopes(overview)).toBe(2);
  });

  it('filters conflicts by severity and builds searchable catalog options excluding deleted items', () => {
    const conflicts = [
      { id: '1', severity: 'high' },
      { id: '2', severity: 'medium' },
      { id: '3', severity: 'low' },
    ];
    expect(filterConflictsBySeverity(conflicts, 'all')).toHaveLength(3);
    expect(filterConflictsBySeverity(conflicts, 'high')).toEqual([{ id: '1', severity: 'high' }]);
    expect(filterConflictsBySeverity(conflicts, 'low')).toEqual([{ id: '3', severity: 'low' }]);

    const { entityOptions, relationshipOptions } = buildCatalogSelectOptions({
      entityTypes: [{ id: 't1', name: '模块' }],
      relationshipTypes: [{ id: 'rt1', name: '依赖' }],
      entities: [
        { id: 'e1', entity_type_id: 't1', name: '网关', description: '入口', is_deleted: false },
        { id: 'e2', entity_type_id: 't1', name: '调度器', description: '', is_deleted: false },
        { id: 'e3', entity_type_id: 't1', name: '废弃服务', description: '', is_deleted: true },
      ],
      relationships: [
        { id: 'r1', relationship_type_id: 'rt1', source_entity_id: 'e1', target_entity_id: 'e2', description: '调用', is_deleted: false },
        { id: 'r2', relationship_type_id: 'rt1', source_entity_id: 'e1', target_entity_id: 'e3', description: '', is_deleted: true },
      ],
    });
    expect(entityOptions).toHaveLength(2);
    expect(entityOptions[0].label).toBe('[模块] 网关');
    expect(relationshipOptions).toHaveLength(1);
    expect(relationshipOptions[0].label).toBe('[依赖] 网关 → 调度器（调用）');
    expect(ontologyHref('entity', 'http://localhost/project#project=g1')).toBe('/ontology#entities');
    expect(ontologyHref('relationship', 'http://localhost/console/project')).toBe('/console/ontology#relationships');
  });
});

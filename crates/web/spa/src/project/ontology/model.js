import { buildPageHref } from '../../shell/router.js';

export const CHANGE_ACTION_META = {
  create: { label: '新增', color: 'success' },
  update: { label: '修改', color: 'processing' },
  delete: { label: '删除', color: 'error' },
};

export const CHANGE_ACTION_OPTIONS = [
  { value: 'create', label: '新增' },
  { value: 'update', label: '修改' },
  { value: 'delete', label: '删除' },
];

export const CONFLICT_KIND_META = {
  entity_overlap: { label: '同实体冲突', color: 'error' },
  relationship_overlap: { label: '同关系冲突', color: 'error' },
  entity_relationship_coupling: { label: '端点耦合冲突', color: 'warning' },
  adjacent_dependency: { label: '相邻依赖波及', color: 'blue' },
};

export const CONFLICT_SEVERITY_META = {
  high: { label: '高冲突', color: 'error' },
  medium: { label: '中冲突', color: 'warning' },
  low: { label: '波及提醒', color: 'blue' },
};

export const CONFLICT_SCOPE_META = {
  cross_project: { label: '跨项目', color: 'magenta' },
  intra_project: { label: '同项目子项间', color: 'purple' },
};

export const RESOLVED_STATUS_META = {
  active: { label: '正常', color: 'success' },
  deleted: { label: '本体已软删除', color: 'error' },
  missing: { label: '本体不存在', color: 'warning' },
  unavailable: { label: '本体未启用', color: 'default' },
};

export const SEVERITY_FILTER_OPTIONS = [
  { value: 'all', label: '全部' },
  { value: 'high', label: '高冲突' },
  { value: 'medium', label: '端点耦合' },
  { value: 'low', label: '依赖波及' },
];

export function actionMeta(action) {
  return CHANGE_ACTION_META[action] || { label: action || '变更', color: 'default' };
}

export function conflictKindMeta(kind) {
  return CONFLICT_KIND_META[kind] || { label: kind || '冲突', color: 'default' };
}

export function conflictSeverityMeta(severity) {
  return CONFLICT_SEVERITY_META[severity] || { label: severity || '提示', color: 'default' };
}

export function conflictScopeMeta(scope) {
  return CONFLICT_SCOPE_META[scope] || { label: scope || '', color: 'default' };
}

export function resolvedStatusMeta(status) {
  return RESOLVED_STATUS_META[status] || { label: status || '未知', color: 'default' };
}

export function normalizeSummary(summary) {
  const recorded = Boolean(summary?.recorded);
  return {
    recorded,
    skipped: Boolean(summary?.skipped) && !recorded,
    entity_count: Number(summary?.entity_count || 0),
    relationship_count: Number(summary?.relationship_count || 0),
    direct_count: Number(summary?.direct_count || 0),
    inherited_count: Number(summary?.inherited_count || 0),
    conflict_count: Number(summary?.conflict_count || 0),
    high_conflict_count: Number(summary?.high_conflict_count || 0),
    medium_conflict_count: Number(summary?.medium_conflict_count || 0),
    low_conflict_count: Number(summary?.low_conflict_count || 0),
    drifted_count: Number(summary?.drifted_count || 0),
    missing_or_deleted_count: Number(summary?.missing_or_deleted_count || 0),
    has_conflicts: Boolean(summary?.has_conflicts),
  };
}

export function normalizeScopeReport(data) {
  const rawSummary = normalizeSummary(data?.summary);
  const entities = Array.isArray(data?.entities) ? data.entities : [];
  const relationships = Array.isArray(data?.relationships) ? data.relationships : [];
  const conflicts = Array.isArray(data?.conflicts) ? data.conflicts : [];
  const recorded = Boolean(data?.recorded ?? (entities.length > 0 || relationships.length > 0));
  const skipped = Boolean(data?.skipped ?? rawSummary.skipped) && !recorded;
  const skip_note = skipped ? String(data?.skip_note || '') : '';
  const summary = { ...rawSummary, recorded, skipped };
  return {
    scope: data?.scope || null,
    recorded,
    skipped,
    skip_note,
    ontology_available: data?.ontology_available !== false,
    summary,
    entities,
    relationships,
    conflicts,
  };
}

export function filterConflictsBySeverity(conflicts, severity) {
  const items = Array.isArray(conflicts) ? conflicts : [];
  if (!severity || severity === 'all') return items;
  return items.filter((item) => item?.severity === severity);
}

export function ontologySummarySearchText(record) {
  const summary = normalizeSummary(record?.ontology_summary);
  if (summary.recorded) {
    const status = summary.has_conflicts ? `冲突 ${summary.conflict_count}` : '无冲突';
    return `已录入 ${summary.entity_count}实体 ${status}`;
  }
  if (summary.skipped) return '已跳过';
  return '未录入';
}

export function countConflictingActiveScopes(overview) {
  const goals = Array.isArray(overview?.goals) ? overview.goals : [];
  const standalone = Array.isArray(overview?.standalone_initiatives) ? overview.standalone_initiatives : [];
  const activeGoalConflicts = goals.filter(
    (g) => g?.status !== 'archived' && g?.ontology_summary?.has_conflicts,
  ).length;
  const standaloneConflicts = standalone.filter((i) => i?.ontology_summary?.has_conflicts).length;
  return activeGoalConflicts + standaloneConflicts;
}

export function buildCatalogSelectOptions({ entityTypes = [], relationshipTypes = [], entities = [], relationships = [] }) {
  const entityTypeById = new Map(entityTypes.map((t) => [t.id, t]));
  const relTypeById = new Map(relationshipTypes.map((t) => [t.id, t]));
  const entityById = new Map(entities.map((e) => [e.id, e]));

  const entityOptions = entities
    .filter((e) => !e.is_deleted)
    .map((e) => {
      const typeName = entityTypeById.get(e.entity_type_id)?.name || '实体';
      return {
        value: e.id,
        label: `[${typeName}] ${e.name}`,
        searchText: `${typeName} ${e.name} ${e.description || ''} ${e.id}`.toLowerCase(),
      };
    });

  const relationshipOptions = relationships
    .filter((r) => !r.is_deleted)
    .map((r) => {
      const typeName = relTypeById.get(r.relationship_type_id)?.name || '关系';
      const src = entityById.get(r.source_entity_id)?.name || r.source_entity_id;
      const dst = entityById.get(r.target_entity_id)?.name || r.target_entity_id;
      const note = r.description ? `（${r.description}）` : '';
      return {
        value: r.id,
        label: `[${typeName}] ${src} → ${dst}${note}`,
        searchText: `${typeName} ${src} ${dst} ${r.description || ''} ${r.id}`.toLowerCase(),
      };
    });

  return { entityOptions, relationshipOptions };
}

export function ontologyHref(kind, currentHref) {
  const href = currentHref || (typeof window !== 'undefined' ? window.location.href : 'http://localhost/');
  const page = kind === 'relationship' ? 'ontologyRelationships' : 'ontologyEntities';
  return buildPageHref(page, href);
}

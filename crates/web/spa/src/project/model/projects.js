import { progressOf } from './catalog.js';

export const PROJECT_STATUS_ACTIVE = '进行中';
export const PROJECT_STATUS_ARCHIVED = '已归档';

export const PROJECT_STATUS_OPTIONS = Object.freeze([
  Object.freeze({ label: PROJECT_STATUS_ACTIVE, value: PROJECT_STATUS_ACTIVE }),
  Object.freeze({ label: PROJECT_STATUS_ARCHIVED, value: PROJECT_STATUS_ARCHIVED }),
]);

export const PROJECT_STATUS_FILTER_OPTIONS = Object.freeze([
  Object.freeze({ label: PROJECT_STATUS_ACTIVE, value: 'active' }),
  Object.freeze({ label: PROJECT_STATUS_ARCHIVED, value: 'archived' }),
  Object.freeze({ label: '全部', value: 'all' }),
]);

export const DEFAULT_PROJECT_FILTERS = Object.freeze({
  status: Object.freeze([PROJECT_STATUS_ACTIVE]),
});

export function projectStatusLabel(goal) {
  return goal?.status === 'archived' ? PROJECT_STATUS_ARCHIVED : PROJECT_STATUS_ACTIVE;
}

export function projectStatusFilterValue(values) {
  const unique = [...new Set(Array.isArray(values) ? values : [])];
  if (unique.length !== 1) return 'all';
  if (unique[0] === PROJECT_STATUS_ACTIVE) return 'active';
  if (unique[0] === PROJECT_STATUS_ARCHIVED) return 'archived';
  return 'all';
}

export function projectStatusFilterSelection(mode) {
  if (mode === 'active') return [PROJECT_STATUS_ACTIVE];
  if (mode === 'archived') return [PROJECT_STATUS_ARCHIVED];
  return [];
}

export function compareProjectsByUpdatedAsc(a, b) {
  const updatedDiff = (Number(a?.updated_at) || 0) - (Number(b?.updated_at) || 0);
  if (updatedDiff !== 0) return updatedDiff;
  const createdDiff = (Number(a?.created_at) || 0) - (Number(b?.created_at) || 0);
  if (createdDiff !== 0) return createdDiff;
  return String(b?.id || '').localeCompare(String(a?.id || ''));
}

export function compareProjectsByUpdatedDesc(a, b) {
  return compareProjectsByUpdatedAsc(b, a);
}

export function projectRows(overview) {
  return (overview?.goals || [])
    .map((goal) => ({
      ...goal,
      progress: progressOf((goal.initiatives || []).flatMap((item) => item.todos || [])),
    }))
    .sort(compareProjectsByUpdatedDesc);
}

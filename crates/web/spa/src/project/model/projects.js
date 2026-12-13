import dayjs from 'dayjs';
import { progressOf } from './catalog.js';

export const PROJECT_STATUS_ACTIVE = '进行中';
export const PROJECT_STATUS_ARCHIVED = '已归档';
export const DEFAULT_PROJECT_CREATED_DAYS = 7;

export const PROJECT_STATUS_OPTIONS = Object.freeze([
  Object.freeze({ label: PROJECT_STATUS_ACTIVE, value: PROJECT_STATUS_ACTIVE }),
  Object.freeze({ label: PROJECT_STATUS_ARCHIVED, value: PROJECT_STATUS_ARCHIVED }),
]);

export const PROJECT_STATUS_FILTER_OPTIONS = Object.freeze([
  Object.freeze({ label: PROJECT_STATUS_ACTIVE, value: 'active' }),
  Object.freeze({ label: PROJECT_STATUS_ARCHIVED, value: 'archived' }),
  Object.freeze({ label: '全部', value: 'all' }),
]);

export const PROJECT_EXTRA_FILTERS = Object.freeze([
  Object.freeze({ key: 'created', kind: 'date', searchValue: (row) => row?.created_at }),
]);

export function projectCreatedRangeForDays(days, now = Date.now()) {
  const span = Math.max(1, Number(days) || 1);
  const end = dayjs(now).endOf('day').valueOf();
  const start = dayjs(now).subtract(span - 1, 'day').startOf('day').valueOf();
  return Object.freeze([start, end]);
}

export function defaultProjectFilters(now = Date.now()) {
  return Object.freeze({
    status: Object.freeze([PROJECT_STATUS_ACTIVE]),
    created: projectCreatedRangeForDays(DEFAULT_PROJECT_CREATED_DAYS, now),
  });
}

export function projectCreatedRangePickerValue(range) {
  if (!Array.isArray(range)) return [null, null];
  const start = range[0] != null ? dayjs(range[0]) : null;
  const end = range[1] != null ? dayjs(range[1]) : null;
  if (!start && !end) return [null, null];
  return [start, end];
}

export function projectCreatedRangeSelection(dates) {
  if (!Array.isArray(dates)) return [null, null];
  const start = dates[0] ? dayjs(dates[0]).startOf('day').valueOf() : null;
  const end = dates[1] ? dayjs(dates[1]).endOf('day').valueOf() : null;
  return [start, end];
}

export const PROJECT_CREATED_RANGE_PRESETS = Object.freeze([
  Object.freeze({ label: '今天', value: () => projectCreatedRangePickerValue(projectCreatedRangeForDays(1)) }),
  Object.freeze({ label: '近 7 天', value: () => projectCreatedRangePickerValue(projectCreatedRangeForDays(7)) }),
  Object.freeze({ label: '近 30 天', value: () => projectCreatedRangePickerValue(projectCreatedRangeForDays(30)) }),
  Object.freeze({ label: '近 90 天', value: () => projectCreatedRangePickerValue(projectCreatedRangeForDays(90)) }),
]);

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

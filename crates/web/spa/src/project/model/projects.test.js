import dayjs from 'dayjs';
import { describe, expect, it } from 'vitest';
import {
  DEFAULT_PROJECT_CREATED_DAYS,
  PROJECT_CREATED_RANGE_PRESETS,
  PROJECT_EXTRA_FILTERS,
  PROJECT_STATUS_ACTIVE,
  PROJECT_STATUS_ARCHIVED,
  compareProjectsByUpdatedAsc,
  compareProjectsByUpdatedDesc,
  defaultProjectFilters,
  projectCreatedRangeForDays,
  projectCreatedRangePickerValue,
  projectCreatedRangeSelection,
  projectRows,
  projectStatusFilterSelection,
  projectStatusFilterValue,
  projectStatusLabel,
} from './projects.js';

describe('project list model', () => {
  it('maps project status labels and filter selections consistently', () => {
    const now = dayjs('2026-12-13T15:30:00').valueOf();
    expect(DEFAULT_PROJECT_CREATED_DAYS).toBe(7);
    expect(defaultProjectFilters(now)).toEqual({
      status: [PROJECT_STATUS_ACTIVE],
      created: [
        dayjs('2026-12-07').startOf('day').valueOf(),
        dayjs('2026-12-13').endOf('day').valueOf(),
      ],
    });
    expect(projectStatusLabel({ status: 'active' })).toBe(PROJECT_STATUS_ACTIVE);
    expect(projectStatusLabel({ status: 'archived' })).toBe(PROJECT_STATUS_ARCHIVED);
    expect(projectStatusLabel({})).toBe(PROJECT_STATUS_ACTIVE);

    expect(projectStatusFilterValue([PROJECT_STATUS_ACTIVE])).toBe('active');
    expect(projectStatusFilterValue([PROJECT_STATUS_ACTIVE, PROJECT_STATUS_ACTIVE])).toBe('active');
    expect(projectStatusFilterValue([PROJECT_STATUS_ARCHIVED])).toBe('archived');
    expect(projectStatusFilterValue([PROJECT_STATUS_ACTIVE, PROJECT_STATUS_ARCHIVED])).toBe('all');
    expect(projectStatusFilterValue([])).toBe('all');
    expect(projectStatusFilterValue(undefined)).toBe('all');

    expect(projectStatusFilterSelection('active')).toEqual([PROJECT_STATUS_ACTIVE]);
    expect(projectStatusFilterSelection('archived')).toEqual([PROJECT_STATUS_ARCHIVED]);
    expect(projectStatusFilterSelection('all')).toEqual([]);
  });

  it('computes inclusive created-time ranges, picker conversions, and presets', () => {
    const now = dayjs('2026-12-13T22:05:10').valueOf();
    const todayRange = projectCreatedRangeForDays(1, now);
    expect(todayRange).toEqual([
      dayjs('2026-12-13').startOf('day').valueOf(),
      dayjs('2026-12-13').endOf('day').valueOf(),
    ]);

    const weekRange = projectCreatedRangeForDays(7, now);
    expect(weekRange).toEqual([
      dayjs('2026-12-07').startOf('day').valueOf(),
      dayjs('2026-12-13').endOf('day').valueOf(),
    ]);
    expect(dayjs(weekRange[1]).diff(dayjs(weekRange[0]), 'day')).toBe(6);

    const pickerVal = projectCreatedRangePickerValue(weekRange);
    expect(pickerVal[0].format('YYYY-MM-DD')).toBe('2026-12-07');
    expect(pickerVal[1].format('YYYY-MM-DD')).toBe('2026-12-13');
    expect(projectCreatedRangePickerValue(null)).toEqual([null, null]);
    expect(projectCreatedRangePickerValue([null, null])).toEqual([null, null]);

    expect(projectCreatedRangeSelection([dayjs('2026-12-01T14:22:00'), dayjs('2026-12-05T09:10:00')])).toEqual([
      dayjs('2026-12-01').startOf('day').valueOf(),
      dayjs('2026-12-05').endOf('day').valueOf(),
    ]);
    expect(projectCreatedRangeSelection(null)).toEqual([null, null]);

    expect(PROJECT_EXTRA_FILTERS).toHaveLength(1);
    expect(PROJECT_EXTRA_FILTERS[0].key).toBe('created');
    expect(PROJECT_EXTRA_FILTERS[0].kind).toBe('date');
    expect(PROJECT_EXTRA_FILTERS[0].searchValue({ created_at: now })).toBe(now);

    expect(PROJECT_CREATED_RANGE_PRESETS.map((p) => p.label)).toEqual(['今天', '近 7 天', '近 30 天', '近 90 天']);
    for (const preset of PROJECT_CREATED_RANGE_PRESETS) {
      const [start, end] = preset.value();
      expect(dayjs.isDayjs(start)).toBe(true);
      expect(dayjs.isDayjs(end)).toBe(true);
      expect(start.valueOf()).toBeLessThanOrEqual(end.valueOf());
    }
  });

  it('orders projects by updated_at descending with deterministic tie-breaking and without mutating input', () => {
    const goals = [
      { id: 'p-old', title: '旧项目', status: 'active', created_at: 100, updated_at: 1000, initiatives: [] },
      { id: 'p-tie-b', title: '同时间 B', status: 'active', created_at: 200, updated_at: 2000, initiatives: [] },
      { id: 'p-tie-a', title: '同时间 A', status: 'active', created_at: 200, updated_at: 2000, initiatives: [] },
      { id: 'p-tie-newer-created', title: '后创建同更新', status: 'active', created_at: 300, updated_at: 2000, initiatives: [] },
      {
        id: 'p-newest',
        title: '最新更新',
        status: 'archived',
        created_at: 50,
        updated_at: 3000,
        initiatives: [{ id: 'i1', todos: [{ id: 't1', board_status: 'done' }, { id: 't2', board_status: 'todo' }] }],
      },
    ];
    const snapshot = goals.map((g) => g.id);
    const rows = projectRows({ goals });

    expect(rows.map((r) => r.id)).toEqual(['p-newest', 'p-tie-newer-created', 'p-tie-a', 'p-tie-b', 'p-old']);
    expect(rows[0].progress).toEqual({ total: 2, done: 1, percent: 50 });
    expect(goals.map((g) => g.id)).toEqual(snapshot);
    expect([...rows].sort(compareProjectsByUpdatedAsc).map((r) => r.id)).toEqual(['p-old', 'p-tie-b', 'p-tie-a', 'p-tie-newer-created', 'p-newest']);
    expect(compareProjectsByUpdatedDesc(rows[0], rows[0])).toBe(0);
  });
});

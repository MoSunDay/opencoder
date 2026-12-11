import { describe, expect, it } from 'vitest';
import {
  DEFAULT_PROJECT_FILTERS,
  PROJECT_STATUS_ACTIVE,
  PROJECT_STATUS_ARCHIVED,
  compareProjectsByUpdatedAsc,
  compareProjectsByUpdatedDesc,
  projectRows,
  projectStatusFilterSelection,
  projectStatusFilterValue,
  projectStatusLabel,
} from './projects.js';

describe('project list model', () => {
  it('maps project status labels and filter selections consistently', () => {
    expect(DEFAULT_PROJECT_FILTERS).toEqual({ status: [PROJECT_STATUS_ACTIVE] });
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

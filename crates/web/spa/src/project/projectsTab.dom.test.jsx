// @vitest-environment jsdom
import dayjs from 'dayjs';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import '../test/setup-dom.js';

const api = vi.hoisted(() => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPut: vi.fn(), apiPatch: vi.fn(), apiDel: vi.fn() }));
vi.mock('../api.js', () => api);

import { setIdentity } from '../store.js';
import { ProjectsTab } from './projectsTab.jsx';
import { ProjectViewState } from './views/viewState.jsx';

const NOW = new Date('2026-12-13T12:00:00');
const dayTs = (offsetDays, hour = 10) => dayjs(NOW).add(offsetDays, 'day').hour(hour).minute(0).second(0).millisecond(0).valueOf();

const overview = {
  goals: [
    { id: 'p-older', title: '较早更新项目', status: 'active', created_at: dayTs(-5), updated_at: dayTs(-3), initiatives: [] },
    { id: 'p-archived', title: '已归档项目', status: 'archived', created_at: dayTs(-2), updated_at: dayTs(0, 11), initiatives: [] },
    { id: 'p-newer', title: '最近更新项目', status: 'active', created_at: dayTs(-1), updated_at: dayTs(0, 10), initiatives: [] },
    { id: 'p-expired-active', title: '十天前进行中项目', status: 'active', created_at: dayTs(-10), updated_at: dayTs(0, 9), initiatives: [] },
    { id: 'p-expired-archived', title: '十天前已归档项目', status: 'archived', created_at: dayTs(-10), updated_at: dayTs(-1), initiatives: [] },
  ],
  standalone_initiatives: [],
  backlog: [],
  tags: [],
};

const rowKeys = () => [...screen.getByLabelText('项目表格').querySelectorAll('tbody tr[data-row-key]')].map((tr) => tr.dataset.rowKey);

const renderTab = (data = overview) => render(
  <ProjectViewState>
    <ProjectsTab overview={data} loading={false} refresh={vi.fn()} onNotice={vi.fn()} openProject={vi.fn()} />
  </ProjectViewState>,
);

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  vi.setSystemTime(NOW);
  vi.resetAllMocks();
  setIdentity({ name: 'editor', role: 'editor' });
});

afterEach(() => {
  vi.useRealTimers();
});

it('defaults to active projects created within 7 days sorted by latest updated_at and combines status + created time filters', () => {
  renderTab();
  const table = screen.getByLabelText('项目表格');
  expect(rowKeys()).toEqual(['p-newer', 'p-older']);
  expect(within(table).queryByText('已归档项目')).toBeNull();
  expect(within(table).queryByText('十天前进行中项目')).toBeNull();

  const statusToggle = within(table).getByLabelText('项目状态筛选');
  expect(within(statusToggle).getByRole('radio', { name: '进行中' }).checked).toBe(true);

  const createdGroup = within(table).getByRole('group', { name: '项目创建时间筛选' });
  expect(within(createdGroup).getByPlaceholderText('创建开始日期').value).toBe('2026-12-07');
  expect(within(createdGroup).getByPlaceholderText('创建结束日期').value).toBe('2026-12-13');
  const clearAllBtn = within(table).getByRole('button', { name: '清除全部列筛选' });
  expect(table.querySelector('.project-table-toolbar-end')).toBeNull();
  expect(statusToggle.compareDocumentPosition(createdGroup) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(createdGroup.compareDocumentPosition(clearAllBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

  fireEvent.click(within(statusToggle).getByText('已归档'));
  expect(rowKeys()).toEqual(['p-archived']);
  expect(within(table).queryByText('十天前已归档项目')).toBeNull();

  fireEvent.click(within(statusToggle).getByText('全部'));
  expect(rowKeys()).toEqual(['p-archived', 'p-newer', 'p-older']);

  fireEvent.click(within(statusToggle).getByText('进行中'));
  expect(rowKeys()).toEqual(['p-newer', 'p-older']);

  const clearDateBtn = createdGroup.querySelector('.ant-picker-clear');
  expect(clearDateBtn).toBeTruthy();
  fireEvent.mouseUp(clearDateBtn);
  fireEvent.click(clearDateBtn);
  expect(rowKeys()).toEqual(['p-newer', 'p-expired-active', 'p-older']);
  expect(within(createdGroup).getByPlaceholderText('创建开始日期').value).toBe('');

  fireEvent.click(within(statusToggle).getByText('已归档'));
  expect(rowKeys()).toEqual(['p-archived', 'p-expired-archived']);
});

it('filters by custom created date range via presets and syncs with status filter', async () => {
  renderTab();
  const table = screen.getByLabelText('项目表格');
  const createdGroup = within(table).getByRole('group', { name: '项目创建时间筛选' });
  const startInput = within(createdGroup).getByPlaceholderText('创建开始日期');

  fireEvent.mouseDown(startInput);
  fireEvent.click(startInput);
  const preset30 = await screen.findByText('近 30 天');
  fireEvent.click(preset30);

  await waitFor(() => expect(rowKeys()).toEqual(['p-newer', 'p-expired-active', 'p-older']));
  expect(within(createdGroup).getByPlaceholderText('创建开始日期').value).toBe('2026-11-14');
  expect(within(createdGroup).getByPlaceholderText('创建结束日期').value).toBe('2026-12-13');

  const statusToggle = within(table).getByLabelText('项目状态筛选');
  fireEvent.click(within(statusToggle).getByText('已归档'));
  expect(rowKeys()).toEqual(['p-archived', 'p-expired-archived']);
});

it('syncs the status column search filter with the toolbar and clears both status and created filters cleanly', async () => {
  renderTab();
  const table = screen.getByLabelText('项目表格');
  const statusToggle = within(table).getByLabelText('项目状态筛选');
  const createdGroup = within(table).getByRole('group', { name: '项目创建时间筛选' });

  fireEvent.click(within(table).getByRole('img', { name: '筛选状态' }));
  const filterBox = await screen.findByLabelText('搜索状态');
  expect(filterBox).toBeTruthy();
  const dropdown = filterBox.closest('.project-column-filter');
  fireEvent.click(within(dropdown).getByRole('button', { name: /清\s*除/ }));

  await waitFor(() => expect(rowKeys()).toEqual(['p-archived', 'p-newer', 'p-older']));
  expect(within(statusToggle).getByRole('radio', { name: '全部' }).checked).toBe(true);
  expect(within(table).getByRole('button', { name: '清除全部列筛选' })).toBeTruthy();

  fireEvent.click(within(table).getByRole('button', { name: '清除全部列筛选' }));
  expect(rowKeys()).toEqual(['p-archived', 'p-newer', 'p-expired-active', 'p-expired-archived', 'p-older']);
  expect(within(statusToggle).getByRole('radio', { name: '全部' }).checked).toBe(true);
  expect(within(createdGroup).getByPlaceholderText('创建开始日期').value).toBe('');
  expect(within(table).queryByRole('button', { name: '清除全部列筛选' })).toBeNull();
});

it('toggles updated_at column sort order between descending and ascending', () => {
  renderTab();
  const table = screen.getByLabelText('项目表格');
  expect(rowKeys()).toEqual(['p-newer', 'p-older']);

  const updatedHeader = within(table).getByRole('columnheader', { name: /更新时间/ });
  const sorter = updatedHeader.querySelector('.ant-table-column-sorters') || updatedHeader;
  fireEvent.click(sorter);
  expect(rowKeys()).toEqual(['p-older', 'p-newer']);
});

it('distinguishes filtered-empty state from truly empty project list and preserves status and date range across refresh', () => {
  const archivedOnly = {
    goals: [{ id: 'p-arch', title: '仅归档项目', status: 'archived', created_at: dayTs(-2), updated_at: dayTs(-1), initiatives: [] }],
    standalone_initiatives: [],
    backlog: [],
    tags: [],
  };
  const view = renderTab(archivedOnly);
  const table = screen.getByLabelText('项目表格');
  expect(within(table).getByText('没有符合筛选条件的项目')).toBeTruthy();
  expect(within(table).queryByText('还没有项目')).toBeNull();

  fireEvent.click(within(within(table).getByLabelText('项目状态筛选')).getByText('已归档'));
  expect(rowKeys()).toEqual(['p-arch']);

  view.rerender(
    <ProjectViewState>
      <ProjectsTab overview={{ ...archivedOnly, goals: [...archivedOnly.goals] }} loading={false} refresh={vi.fn()} onNotice={vi.fn()} openProject={vi.fn()} />
    </ProjectViewState>,
  );
  expect(rowKeys()).toEqual(['p-arch']);
  expect(within(within(table).getByRole('group', { name: '项目创建时间筛选' })).getByPlaceholderText('创建开始日期').value).toBe('2026-12-07');

  const emptyView = render(
    <ProjectViewState>
      <ProjectsTab overview={{ goals: [], standalone_initiatives: [], backlog: [], tags: [] }} loading={false} refresh={vi.fn()} onNotice={vi.fn()} openProject={vi.fn()} />
    </ProjectViewState>,
  );
  expect(within(emptyView.container).getByText('还没有项目')).toBeTruthy();
});

it('shows Ontology change summary badges and opens global conflicts modal without disturbing filter toolbar', async () => {
  const withOnto = {
    ...overview,
    goals: overview.goals.map((g) => (
      g.id === 'p-newer'
        ? { ...g, ontology_summary: { recorded: true, entity_count: 2, relationship_count: 1, conflict_count: 1, high_conflict_count: 1, has_conflicts: true } }
        : g.id === 'p-older'
          ? { ...g, ontology_summary: { recorded: false, skipped: true } }
          : g
    )),
  };
  api.apiGet.mockResolvedValue({
    ontology_available: true,
    summary: { recorded_projects: 1, recorded_initiatives: 0, total_entities: 2, total_relationships: 1, total_conflicts: 0, high_conflicts: 0, medium_conflicts: 0, low_conflicts: 0 },
    conflicts: [],
  });
  const openProject = vi.fn();
  render(
    <ProjectViewState>
      <ProjectsTab overview={withOnto} loading={false} refresh={vi.fn()} onNotice={vi.fn()} openProject={openProject} openInitiative={vi.fn()} />
    </ProjectViewState>,
  );
  const table = screen.getByLabelText('项目表格');
  expect(within(table).getByText('2实体')).toBeTruthy();
  expect(within(table).getByText('已跳过')).toBeTruthy();
  expect(within(table).queryByText(/实\/|关系/)).toBeNull();
  expect(within(table).getByText('冲突 1')).toBeTruthy();
  fireEvent.click(within(table).getByText('冲突 1'));
  expect(openProject).toHaveBeenCalledWith('p-newer', 'ontology');
  fireEvent.click(within(table).getByText('已跳过'));
  expect(openProject).toHaveBeenCalledWith('p-older', 'ontology');

  fireEvent.click(within(table).getByRole('button', { name: /Ontology 冲突总览/ }));
  expect(await screen.findByText('Ontology 变更冲突总览')).toBeTruthy();
});


it('toggles Ontology skipped state from the project row action menu', async () => {
  api.apiPut.mockResolvedValue({ recorded: false, skipped: true, summary: { recorded: false, skipped: true } });
  const refresh = vi.fn().mockResolvedValue(undefined);
  const onNotice = vi.fn();
  render(
    <ProjectViewState>
      <ProjectsTab overview={overview} loading={false} refresh={refresh} onNotice={onNotice} openProject={vi.fn()} openInitiative={vi.fn()} />
    </ProjectViewState>,
  );
  const table = screen.getByLabelText('项目表格');
  const firstRow = table.querySelector('tbody tr[data-row-key="p-newer"]');
  fireEvent.click(within(firstRow).getByRole('button', { name: /操\s*作/ }));
  fireEvent.click(await screen.findByText('跳过 Ontology'));
  await waitFor(() =>
    expect(api.apiPut).toHaveBeenCalledWith('/api/project/goals/p-newer/ontology-status', {
      skipped: true,
      note: '',
    }),
  );
  expect(refresh).toHaveBeenCalled();
  expect(onNotice).toHaveBeenCalled();
});

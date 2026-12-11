// @vitest-environment jsdom
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import '../test/setup-dom.js';

const api = vi.hoisted(() => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPatch: vi.fn(), apiDel: vi.fn() }));
vi.mock('../api.js', () => api);

import { setIdentity } from '../store.js';
import { ProjectsTab } from './projectsTab.jsx';
import { ProjectViewState } from './views/viewState.jsx';

const overview = {
  goals: [
    { id: 'p-older', title: '较早更新项目', status: 'active', created_at: 1000, updated_at: 1000, initiatives: [] },
    { id: 'p-archived', title: '已归档项目', status: 'archived', created_at: 1500, updated_at: 3000, initiatives: [] },
    { id: 'p-newer', title: '最近更新项目', status: 'active', created_at: 1200, updated_at: 2000, initiatives: [] },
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
  vi.resetAllMocks();
  setIdentity({ name: 'editor', role: 'editor' });
});

it('defaults to active projects sorted by latest updated_at and switches status via toolbar', () => {
  renderTab();
  const table = screen.getByLabelText('项目表格');
  expect(rowKeys()).toEqual(['p-newer', 'p-older']);
  expect(within(table).queryByText('已归档项目')).toBeNull();

  const statusToggle = within(table).getByLabelText('项目状态筛选');
  expect(within(statusToggle).getByRole('radio', { name: '进行中' }).checked).toBe(true);

  fireEvent.click(within(statusToggle).getByText('已归档'));
  expect(rowKeys()).toEqual(['p-archived']);
  expect(within(table).queryByText('最近更新项目')).toBeNull();

  fireEvent.click(within(statusToggle).getByText('全部'));
  expect(rowKeys()).toEqual(['p-archived', 'p-newer', 'p-older']);

  fireEvent.click(within(statusToggle).getByText('进行中'));
  expect(rowKeys()).toEqual(['p-newer', 'p-older']);
});

it('syncs the status column search filter with the toolbar and clears all filters cleanly', async () => {
  renderTab();
  const table = screen.getByLabelText('项目表格');
  const statusToggle = within(table).getByLabelText('项目状态筛选');

  fireEvent.click(within(table).getByRole('img', { name: '筛选状态' }));
  const filterBox = await screen.findByLabelText('搜索状态');
  expect(filterBox).toBeTruthy();
  const dropdown = filterBox.closest('.project-column-filter');
  fireEvent.click(within(dropdown).getByRole('button', { name: /清\s*除/ }));

  await waitFor(() => expect(rowKeys()).toEqual(['p-archived', 'p-newer', 'p-older']));
  expect(within(statusToggle).getByRole('radio', { name: '全部' }).checked).toBe(true);
  expect(within(table).queryByRole('button', { name: '清除全部列筛选' })).toBeNull();

  fireEvent.click(within(statusToggle).getByText('已归档'));
  expect(rowKeys()).toEqual(['p-archived']);
  fireEvent.click(within(table).getByRole('button', { name: '清除全部列筛选' }));
  expect(rowKeys()).toEqual(['p-archived', 'p-newer', 'p-older']);
  expect(within(statusToggle).getByRole('radio', { name: '全部' }).checked).toBe(true);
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

it('distinguishes filtered-empty state from truly empty project list and preserves status across refresh', () => {
  const archivedOnly = {
    goals: [{ id: 'p-arch', title: '仅归档项目', status: 'archived', created_at: 1000, updated_at: 2000, initiatives: [] }],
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

  const emptyView = render(
    <ProjectViewState>
      <ProjectsTab overview={{ goals: [], standalone_initiatives: [], backlog: [], tags: [] }} loading={false} refresh={vi.fn()} onNotice={vi.fn()} openProject={vi.fn()} />
    </ProjectViewState>,
  );
  expect(within(emptyView.container).getByText('还没有项目')).toBeTruthy();
});

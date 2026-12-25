// @vitest-environment jsdom
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import '../test/setup-dom.js';
const api = vi.hoisted(() => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPatch: vi.fn(), apiDel: vi.fn(), apiPut: vi.fn() }));
vi.mock('../api.js', () => api);
vi.mock('../fleet/detail.jsx', () => ({ ExecutionView: () => null }));
import { ProjectPanel } from './project.jsx';
const snapshot = {
  tags: [{ id: 'tag1', scope_type: 'project', scope_id: 'p1', name: '前端' }],
  goals: [{ id: 'p1', title: '项目甲', status: 'active', created_at: Date.now(), updated_at: Date.now(), initiatives: [{ id: 's1', title: '子项甲', goal_id: 'p1', todos: [
    { id: 't1', title: '子项任务', draft: '说明', board_status: 'todo', initiative_id: 's1', tag_ids: ['tag1'] },
    { id: 't2', title: '完成任务', board_status: 'done', initiative_id: 's1', tag_ids: [] },
  ] }] }], standalone_initiatives: [{ id: 's2', title: '独立子项', todos: [] }],
  backlog: [{ id: 't3', title: '未归属任务', draft: '', board_status: 'backlog', tag_ids: [] }],
};
beforeEach(() => {
  window.history.replaceState(null, '', '/');
  Object.values(api).forEach((method) => method.mockReset());
  api.apiGet.mockImplementation((path) => Promise.resolve(path.startsWith('/api/project/overview') ? snapshot : path === '/api/project/people' ? { people: [] } : { assignments: [] }));
  api.apiPost.mockResolvedValue({ id: 'created' }); api.apiPatch.mockResolvedValue({ ok: true }); api.apiDel.mockResolvedValue({ deleted: true });
});
it('has three Overview table tabs and a global TODO table including unassigned work', async () => {
  render(<ProjectPanel onNotice={vi.fn()} />);
  expect(await screen.findByText('项目甲')).toBeTruthy();
  expect(screen.getAllByRole('tab').map((tab) => tab.textContent)).toEqual(['项目', '子项', 'TODO']);
  const projectsTable = screen.getByLabelText('项目表格');
  expect(within(projectsTable).getByRole('columnheader', { name: /^负责人/ })).toBeTruthy();
  expect(within(projectsTable).queryByRole('columnheader', { name: /^关注人/ })).toBeNull();
  expect(projectsTable.querySelector('colgroup col')?.style.width).toBe('440px');
  fireEvent.click(screen.getByRole('tab', { name: 'TODO' }));
  const table = await screen.findByLabelText('TODO 表格');
  expect(within(table).getByRole('columnheader', { name: /^负责人/ })).toBeTruthy();
  expect(within(table).queryByRole('columnheader', { name: /^关注人/ })).toBeNull();
  expect(table.querySelectorAll('colgroup col')[2]?.style.width).toBe('280px');
  expect(within(table).getByText('子项任务')).toBeTruthy();
  expect(within(table).getByText('未归属任务')).toBeTruthy();
  expect(within(table).getByText('前端')).toBeTruthy();
  expect(screen.queryByRole('button', { name: '拖动 子项任务' })).toBeNull();
});
it('opens project progress, then the initiative board and TODO in full-width right-side drawers', async () => {
  render(<ProjectPanel onNotice={vi.fn()} />);
  fireEvent.click(await screen.findByRole('button', { name: '项目甲' }));
  const project = (await screen.findByText('项目 · 项目甲', { exact: true })).closest('[role=dialog]');
  expect(within(project).getAllByText('50%').length).toBeGreaterThan(0);
  expect(within(project).getAllByText('1/2').length).toBeGreaterThan(0);
  fireEvent.click(within(project).getByRole('tab', { name: '子项', exact: true }));
  const projectInitiatives = within(project).getByLabelText('项目内子项表格');
  expect(within(projectInitiatives).queryByRole('columnheader', { name: /^所属项目/ })).toBeNull();
  expect(within(projectInitiatives).getByRole('columnheader', { name: /^子项/ })).toBeTruthy();
  fireEvent.click(within(project).getByText('子项甲', { exact: true }).closest('button'));
  const initiative = (await screen.findByText('子项 · 子项甲', { exact: true })).closest('[role=dialog]');
  expect(initiative.closest('.ant-drawer-content-wrapper').style.width).toBe('100vw');
  expect(initiative.closest('.ant-drawer-content-wrapper').style.maxWidth).toBe('');
  expect(within(initiative).getByRole('button', { name: '子项任务', exact: true }).getAttribute('aria-roledescription')).toBe('sortable');
  fireEvent.change(within(initiative).getByLabelText('搜索子项 TODO'), { target: { value: '子项任务' } });
  expect(within(initiative).getByRole('button', { name: '子项任务', exact: true }).getAttribute('aria-roledescription')).toBe('sortable');
  expect(within(initiative).queryByText('完成任务')).toBeNull();
  fireEvent.click(within(initiative).getByText('子项任务', { exact: true }));
  const todo = (await screen.findByText('TODO · 子项任务', { exact: true })).closest('[role=dialog]');
  expect(todo.closest('.ant-drawer-content-wrapper').style.width).toBe('100vw');
  expect(todo.closest('.ant-drawer-content-wrapper').style.maxWidth).toBe('');
  expect(api.apiGet.mock.calls.some(([path]) => path === '/api/project/todos/t1/executions')).toBe(false);
  fireEvent.click(within(todo).getByRole('tab', { name: '执行', exact: true }));
  await waitFor(() => expect(api.apiGet).toHaveBeenCalledWith('/api/project/todos/t1/executions', { signal: expect.any(AbortSignal) }));
}, 60000);
it('filters a table by its title column and preserves the filter after a refresh', async () => {
  render(<ProjectPanel onNotice={vi.fn()} />);
  fireEvent.click(screen.getByRole('tab', { name: 'TODO' }));
  const table = await screen.findByLabelText('TODO 表格');
  fireEvent.click(within(table).getByRole('img', { name: '筛选TODO' }));
  const search = await screen.findByLabelText('搜索TODO');
  fireEvent.change(search, { target: { value: '未归属' } }); fireEvent.keyDown(search, { key: 'Enter', code: 'Enter' });
  await waitFor(() => expect(within(table).queryByText('子项任务')).toBeNull());
  expect(within(table).getByText('未归属任务')).toBeTruthy();
  fireEvent.click(within(table).getByText('未归属任务', { exact: true }));
  const detail = (await screen.findByText('TODO · 未归属任务', { exact: true })).closest('[role=dialog]');
  const before = api.apiGet.mock.calls.filter(([path]) => path.startsWith('/api/project/overview')).length;
  fireEvent.click(within(detail).getByText('保存 TODO', { exact: true }));
  await waitFor(() => expect(api.apiGet.mock.calls.filter(([path]) => path.startsWith('/api/project/overview')).length).toBeGreaterThan(before));
  fireEvent.click(detail.querySelector('.ant-drawer-close'));
  expect(within(table).queryByText('子项任务')).toBeNull();
  expect(within(table).getByText('未归属任务')).toBeTruthy();
  fireEvent.click(within(table).getByRole('button', { name: '清除全部列筛选' }));
  expect(within(table).getByText('子项任务')).toBeTruthy();
});

it('does not claim 还没有项目 while the first overview fetch is still in flight', async () => {
  let resolveOverview;
  api.apiGet.mockImplementation((path) => {
    if (path.startsWith('/api/project/overview')) return new Promise((resolve) => { resolveOverview = resolve; });
    return Promise.resolve(path === '/api/project/people' ? { people: [] } : { assignments: [] });
  });
  render(<ProjectPanel onNotice={vi.fn()} />);
  await waitFor(() => expect(api.apiGet).toHaveBeenCalledWith('/api/project/overview?view=summary', expect.any(Object)));
  expect(screen.queryByText('还没有项目')).toBeNull();
  await act(async () => { resolveOverview(snapshot); });
  expect(await screen.findByText('项目甲')).toBeTruthy();
});

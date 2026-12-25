// @vitest-environment jsdom
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import '../../test/setup-dom.js';

const api = vi.hoisted(() => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPut: vi.fn(), apiDel: vi.fn() }));
vi.mock('../../api.js', () => api);

import { setIdentity } from '../../store.js';
import { OntologyConflictsModal } from './conflictsModal.jsx';
import { ProjectOntologyPanel } from './panel.jsx';
import { OntologySummaryBadge } from './summaryBadge.jsx';

const E1 = '11111111-1111-4111-8111-111111111111';
const E2 = '22222222-2222-4222-8222-222222222222';
const R1 = '33333333-3333-4333-8333-333333333333';

const sampleReport = {
  scope: { scope_type: 'project', scope_id: 'g1', title: '核心重构', status: 'active', goal_id: 'g1', goal_title: '核心重构', archived: false },
  recorded: true,
  ontology_available: true,
  summary: {
    recorded: true,
    entity_count: 1,
    relationship_count: 1,
    direct_count: 1,
    inherited_count: 1,
    conflict_count: 2,
    high_conflict_count: 1,
    medium_conflict_count: 0,
    low_conflict_count: 1,
    drifted_count: 1,
    missing_or_deleted_count: 1,
    has_conflicts: true,
  },
  entities: [
    {
      change: { id: 'poc-1', scope_type: 'project', scope_id: 'g1', env_key: 'debug', target_kind: 'entity', target_id: E1, action: 'update', note: '调整接口', recorded_revision: 1 },
      source_title: '核心重构',
      direct: true,
      resolved: { status: 'active', name: '调度服务', entity_type_name: '组件', current_revision: 3, revision_drifted: true },
    },
  ],
  relationships: [
    {
      change: { id: 'poc-2', scope_type: 'initiative', scope_id: 'i1', env_key: 'debug', target_kind: 'relationship', target_id: R1, action: 'delete', note: '解耦旧边', recorded_revision: 1 },
      source_title: '子项解耦',
      direct: false,
      resolved: { status: 'deleted', relationship_type_name: '依赖', source_entity_name: '调度服务', target_entity_name: '存储服务', description: '旧依赖', current_revision: 2, revision_drifted: true },
    },
  ],
  conflicts: [
    {
      id: 'eo:1',
      env_key: 'debug',
      kind: 'entity_overlap',
      severity: 'high',
      relation_scope: 'cross_project',
      summary: '同一实体「调度服务」存在并发变更',
      local: { scope_type: 'project', scope_id: 'g1', scope_title: '核心重构', target_kind: 'entity', target_id: E1, target_name: '调度服务', action: 'update' },
      remote: { scope_type: 'project', scope_id: 'g2', scope_title: '并行项目乙', target_kind: 'entity', target_id: E1, target_name: '调度服务', action: 'delete' },
      via_relationship: null,
    },
    {
      id: 'adj:1',
      env_key: 'debug',
      kind: 'adjacent_dependency',
      severity: 'low',
      relation_scope: 'intra_project',
      summary: '相邻本体实体存在「依赖」依赖波及',
      local: { scope_type: 'project', scope_id: 'g1', scope_title: '核心重构', target_kind: 'entity', target_id: E1, target_name: '调度服务', action: 'update' },
      remote: { scope_type: 'initiative', scope_id: 'i2', scope_title: '子项丙', goal_title: '核心重构', target_kind: 'entity', target_id: E2, target_name: '存储服务', action: 'update' },
      via_relationship: { id: R1, relationship_type_name: '依赖', source_entity_name: '调度服务', target_entity_name: '存储服务' },
    },
  ],
};

beforeEach(() => {
  vi.resetAllMocks();
  setIdentity({ name: 'editor', role: 'editor' });
});

it('renders changed entities, relationships, drift/deleted badges, conflicts with filtering and jumps, and delete confirmation', async () => {
  api.apiGet.mockResolvedValue(sampleReport);
  api.apiDel.mockResolvedValue({ deleted: true, id: 'poc-1' });
  const onOpenProject = vi.fn();
  const onOpenInitiative = vi.fn();
  const onRefreshOverview = vi.fn();

  render(
    <ProjectOntologyPanel
      collection="goals"
      scopeId="g1"
      scopeTitle="核心重构"
      active
      onOpenProject={onOpenProject}
      onOpenInitiative={onOpenInitiative}
      onRefreshOverview={onRefreshOverview}
      onNotice={vi.fn()}
    />,
  );

  expect(await screen.findByText('发现 2 项冲突（高冲突 1 / 端点耦合 0 / 依赖波及 1）')).toBeTruthy();
  expect(screen.getByText('1实体')).toBeTruthy();
  expect(screen.queryByText(/\d+\s*关系/)).toBeNull();
  expect(screen.getByText('版本变更 v1→v3')).toBeTruthy();
  expect(screen.getByText('本体已软删除')).toBeTruthy();
  expect(screen.getByText('本项目直接录入')).toBeTruthy();
  expect(screen.getByText('子项 · 子项解耦')).toBeTruthy();
  expect(screen.getByText('调度服务 → 存储服务')).toBeTruthy();

  // Filter conflicts to high only.
  const filter = screen.getByLabelText('冲突严重度筛选');
  fireEvent.click(within(filter).getByText('高冲突'));
  expect(screen.getByText('同一实体「调度服务」存在并发变更')).toBeTruthy();
  expect(screen.queryByText('相邻本体实体存在「依赖」依赖波及')).toBeNull();

  // Click conflicting remote project link.
  fireEvent.click(screen.getByRole('button', { name: '并行项目乙' }));
  expect(onOpenProject).toHaveBeenCalledWith('g2');

  // Click child initiative source link.
  fireEvent.click(screen.getByRole('button', { name: '子项 · 子项解耦' }));
  expect(onOpenInitiative).toHaveBeenCalledWith('i1');

  // Remove direct change requires Popconfirm confirmation.
  fireEvent.click(screen.getByRole('button', { name: '移除' }));
  expect(api.apiDel).not.toHaveBeenCalled();
  fireEvent.click(await screen.findByRole('button', { name: /OK|确\s*定/ }));
  await waitFor(() => expect(api.apiDel).toHaveBeenCalledWith('/api/project/goals/g1/ontology-changes/poc-1'));
  expect(onRefreshOverview).toHaveBeenCalled();
}, 15000);

it('shows real error with retry, isolates stale responses across scope switches, and enforces Viewer read-only', async () => {
  setIdentity({ name: 'viewer', role: 'viewer' });
  let resolveOld;
  api.apiGet
    .mockRejectedValueOnce(new Error('服务暂时不可用'))
    .mockImplementationOnce(() => new Promise((res) => { resolveOld = res; }))
    .mockResolvedValueOnce({ ...sampleReport, scope: { ...sampleReport.scope, scope_id: 'g2', title: '目标二' }, conflicts: [] });

  const view = render(<ProjectOntologyPanel collection="goals" scopeId="g1" scopeTitle="目标一" active />);
  expect(await screen.findByText('服务暂时不可用')).toBeTruthy();
  expect(screen.getByRole('button', { name: '录入变更' }).disabled).toBe(true);
  expect(screen.queryByText('尚未录入 Ontology 变更')).toBeNull();

  fireEvent.click(screen.getByRole('button', { name: /重\s*试/ }));
  view.rerender(<ProjectOntologyPanel collection="goals" scopeId="g2" scopeTitle="目标二" active />);
  expect(await screen.findByText('快速冲突检查通过：未发现与其他进行中项目/子项的 Ontology 变更冲突')).toBeTruthy();

  // Resolve stale g1 request late: must not overwrite g2 state.
  await act(async () => {
    resolveOld?.(sampleReport);
  });
  expect(screen.queryByText('发现 2 项冲突（高冲突 1 / 端点耦合 0 / 依赖波及 1）')).toBeNull();
  expect(screen.queryByRole('button', { name: '移除' })).toBeNull();
});

it('supports recording Ontology changes with preflight conflict check before saving', async () => {
  api.apiGet.mockImplementation((path) => {
    if (path.includes('/ontology-changes')) {
      return Promise.resolve({ ...sampleReport, recorded: false, entities: [], relationships: [], conflicts: [], summary: { recorded: false } });
    }
    if (path.includes('/entity-types')) return Promise.resolve({ items: [{ id: 't1', name: '组件' }] });
    if (path.includes('/relationship-types')) return Promise.resolve({ items: [] });
    if (path.includes('/relationships')) return Promise.resolve({ items: [] });
    if (path.includes('/entities')) return Promise.resolve({ items: [{ id: E1, entity_type_id: 't1', name: '调度服务', is_deleted: false }] });
    return Promise.resolve({});
  });
  api.apiPost.mockImplementation((path) => {
    if (path === '/api/project/ontology-conflicts/check') {
      return Promise.resolve({
        ontology_available: true,
        summary: { total_conflicts: 1, high_conflicts: 1, medium_conflicts: 0, low_conflicts: 0 },
        conflicts: [sampleReport.conflicts[0]],
      });
    }
    return Promise.resolve(sampleReport);
  });

  render(<ProjectOntologyPanel collection="goals" scopeId="g1" scopeTitle="核心重构" active onNotice={vi.fn()} onRefreshOverview={vi.fn()} />);
  fireEvent.click(await screen.findByRole('button', { name: '录入变更' }));

  const select = await screen.findByRole('combobox', { name: '选择 Ontology 实体' });
  fireEvent.mouseDown(select);
  fireEvent.click(await screen.findByText('[组件] 调度服务'));

  fireEvent.click(screen.getByRole('button', { name: '预检冲突' }));
  expect(await screen.findByText(/预检发现 1 项潜在冲突/)).toBeTruthy();
  expect(api.apiPost).toHaveBeenCalledWith(
    '/api/project/ontology-conflicts/check',
    expect.objectContaining({
      exclude_scope_type: 'project',
      exclude_scope_id: 'g1',
      items: [expect.objectContaining({ target_kind: 'entity', target_id: E1, action: 'update' })],
    }),
  );

  fireEvent.click(screen.getByRole('button', { name: '确认录入' }));
  await waitFor(() =>
    expect(api.apiPost).toHaveBeenCalledWith(
      '/api/project/goals/g1/ontology-changes',
      expect.objectContaining({ items: [expect.objectContaining({ target_id: E1 })] }),
    ),
  );
  expect(await screen.findByText('发现 2 项冲突（高冲突 1 / 端点耦合 0 / 依赖波及 1）')).toBeTruthy();
});

it('displays global Ontology conflicts modal and jumps to conflicting project', async () => {
  api.apiGet.mockResolvedValue({
    ontology_available: true,
    summary: { recorded_projects: 2, recorded_initiatives: 1, total_entities: 2, total_relationships: 1, total_conflicts: 1, high_conflicts: 1, medium_conflicts: 0, low_conflicts: 0 },
    conflicts: [sampleReport.conflicts[0]],
  });
  const onClose = vi.fn();
  const onOpenProject = vi.fn();

  render(<OntologyConflictsModal open onClose={onClose} onOpenProject={onOpenProject} onOpenInitiative={vi.fn()} />);
  expect(await screen.findByText('同一实体「调度服务」存在并发变更')).toBeTruthy();
  expect(screen.getByText('涉及实体 2')).toBeTruthy();
  expect(screen.queryByText(/涉及关系/)).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: '并行项目乙' }));
  expect(onClose).toHaveBeenCalled();
  expect(onOpenProject).toHaveBeenCalledWith('g2');
});

it('renders OntologySummaryBadge as entity count only without relationship counts', () => {
  const onClick = vi.fn();
  const { rerender } = render(<OntologySummaryBadge summary={{ recorded: false }} />);
  expect(screen.getByText('未录入')).toBeTruthy();

  rerender(
    <OntologySummaryBadge
      summary={{ recorded: true, entity_count: 3, relationship_count: 2, has_conflicts: false, conflict_count: 0 }}
      onClick={onClick}
    />,
  );
  expect(screen.getByText('3实体')).toBeTruthy();
  expect(screen.getByText('无冲突')).toBeTruthy();
  expect(screen.queryByText(/实\/|关系/)).toBeNull();
  fireEvent.click(screen.getByText('3实体'));
  expect(onClick).toHaveBeenCalledTimes(1);

  rerender(
    <OntologySummaryBadge
      summary={{ recorded: true, entity_count: 0, relationship_count: 2, has_conflicts: true, conflict_count: 1, high_conflict_count: 1 }}
    />,
  );
  expect(screen.getByText('0实体')).toBeTruthy();
  expect(screen.getByText('冲突 1')).toBeTruthy();
  expect(screen.queryByText(/实\/|关系/)).toBeNull();

  rerender(<OntologySummaryBadge summary={{ recorded: false, skipped: true }} onClick={onClick} />);
  expect(screen.getByText('已跳过')).toBeTruthy();
  fireEvent.click(screen.getByText('已跳过'));
  expect(onClick).toHaveBeenCalledTimes(2);
});

it('supports skipping and unskipping Ontology entry inside ProjectOntologyPanel', async () => {
  const unrecorded = {
    ...sampleReport,
    recorded: false,
    skipped: false,
    skip_note: '',
    entities: [],
    relationships: [],
    conflicts: [],
    summary: { recorded: false, skipped: false },
  };
  const skipped = {
    ...unrecorded,
    skipped: true,
    skip_note: '无需本体变更',
    summary: { recorded: false, skipped: true },
  };
  api.apiGet.mockResolvedValue(unrecorded);
  api.apiPut.mockResolvedValueOnce(skipped).mockResolvedValueOnce(unrecorded);
  const onRefreshOverview = vi.fn();

  render(
    <ProjectOntologyPanel
      collection="goals"
      scopeId="g1"
      scopeTitle="文档整理"
      active
      onNotice={vi.fn()}
      onRefreshOverview={onRefreshOverview}
    />,
  );

  expect(await screen.findByText('尚未录入 Ontology 变更')).toBeTruthy();
  fireEvent.click(screen.getAllByRole('button', { name: /跳\s*过/ })[0]);
  await waitFor(() =>
    expect(api.apiPut).toHaveBeenCalledWith('/api/project/goals/g1/ontology-status', {
      skipped: true,
      note: '',
    }),
  );
  expect(await screen.findByText('已跳过 Ontology 录入（无需本体变更）')).toBeTruthy();
  expect(onRefreshOverview).toHaveBeenCalledTimes(1);

  fireEvent.click(screen.getAllByRole('button', { name: /取消跳过/ })[0]);
  await waitFor(() =>
    expect(api.apiPut).toHaveBeenCalledWith('/api/project/goals/g1/ontology-status', {
      skipped: false,
      note: '',
    }),
  );
  expect(await screen.findByText('尚未录入 Ontology 变更')).toBeTruthy();
  expect(onRefreshOverview).toHaveBeenCalledTimes(2);
});

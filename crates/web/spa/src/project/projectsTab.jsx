import { SummaryHistory } from './summary/history.jsx';
import { peopleColumns } from './people/fields.jsx';
import { EditButton } from '../ui/permissions.jsx';
import { Badge, Button, DatePicker, Dropdown, Modal, Segmented, Space, Tag } from 'antd';
import { useMemo, useState } from 'react';
import { apiDel, apiPatch, apiPost } from '../api.js';
import { MdEditDrawer } from './views/mdDrawer.jsx';
import { ProjectTable, TableText, dateColumn } from './views/projectTable.jsx';
import { TodoProgress } from './views/progress.jsx';
import {
  PROJECT_CREATED_RANGE_PRESETS,
  PROJECT_EXTRA_FILTERS,
  PROJECT_STATUS_FILTER_OPTIONS,
  PROJECT_STATUS_OPTIONS,
  compareProjectsByUpdatedAsc,
  defaultProjectFilters,
  projectCreatedRangePickerValue,
  projectCreatedRangeSelection,
  projectRows,
  projectStatusFilterSelection,
  projectStatusFilterValue,
  projectStatusLabel,
} from './model/projects.js';
import { err, ok } from '../notice.js';
import { setScopeOntologyStatus } from './ontology/api.js';
import { OntologyConflictsModal } from './ontology/conflictsModal.jsx';
import { countConflictingActiveScopes, ontologySummarySearchText } from './ontology/model.js';
import { OntologySummaryBadge } from './ontology/summaryBadge.jsx';

export function ProjectsTab({ overview, loading, refresh, onNotice, openProject, openInitiative }) {
  const [modal, contextHolder] = Modal.useModal();
  const [editing, setEditing] = useState(null);
  const [open, setOpen] = useState(false);
  const [conflictsOpen, setConflictsOpen] = useState(false);
  const [skippingId, setSkippingId] = useState('');
  const defaultFilters = useMemo(() => defaultProjectFilters(), []);
  const conflictCount = countConflictingActiveScopes(overview);
  const rows = projectRows(overview);
  const save = async (body) => {
    try {
      if (editing) await apiPatch(`/api/project/goals/${encodeURIComponent(editing.id)}`, body);
      else await apiPost('/api/project/goals', body);
      setOpen(false); await refresh(); onNotice(ok('项目已保存')); return true;
    } catch (error) { onNotice(err(error.message)); return false; }
  };
  const remove = async (row) => {
    try { await apiDel(`/api/project/goals/${encodeURIComponent(row.id)}`); await refresh(); onNotice(ok('项目已删除，子项已转为独立子项')); }
    catch (error) { onNotice(err(error.message)); }
  };
  const toggle = async (row) => {
    try { await apiPatch(`/api/project/goals/${encodeURIComponent(row.id)}`, { status: row.status === 'archived' ? 'active' : 'archived' }); await refresh(); }
    catch (error) { onNotice(err(error.message)); }
  };
  const toggleOntologySkip = async (row) => {
    if (skippingId === row.id) return;
    const nextSkipped = !row.ontology_summary?.skipped;
    setSkippingId(row.id);
    try {
      await setScopeOntologyStatus('goals', row.id, { skipped: nextSkipped });
      await refresh();
      onNotice(ok(nextSkipped ? '已标记跳过 Ontology' : '已取消跳过 Ontology'));
    } catch (error) {
      onNotice(err(error.message));
    } finally {
      setSkippingId('');
    }
  };
  const columns = [
    { title: '项目', key: 'title', width: 440, searchValue: (r) => r.title, render: (_, r) => <Button type="link" className="project-name" onClick={(e) => { e.stopPropagation(); openProject(r.id); }}><TableText>{r.title}</TableText></Button> },
    {
      title: '状态',
      key: 'status',
      width: 100,
      kind: 'enum',
      options: PROJECT_STATUS_OPTIONS,
      searchValue: projectStatusLabel,
      render: (_, r) => <Tag color={r.status === 'archived' ? 'default' : 'blue'}>{projectStatusLabel(r)}</Tag>,
    },
    { title: '子项数', key: 'groups', width: 90, kind: 'number', searchValue: (r) => r.initiatives?.length || 0, render: (_, r) => r.initiatives?.length || 0 },
    { title: 'TODO 数', key: 'todos', width: 100, kind: 'number', searchValue: (r) => r.progress.total, render: (_, r) => r.progress.total },
    { title: '总进度', key: 'progress', width: 170, kind: 'number', searchValue: (r) => r.progress.percent, render: (_, r) => <TodoProgress progress={r.progress} /> },
    { title: 'Ontology 变更', key: 'ontology', width: 185, searchValue: ontologySummarySearchText, render: (_, r) => <OntologySummaryBadge summary={r.ontology_summary} onClick={() => openProject(r.id, 'ontology')} /> },
    ...peopleColumns(),
    { ...dateColumn, width: 170, sorter: compareProjectsByUpdatedAsc, sortDirections: ['descend', 'ascend'], defaultSortOrder: 'descend' },
    { title: '操作', key: 'actions', width: 170, fixed: 'right', render: (_, row) => <Space size={4} wrap onClick={(e) => e.stopPropagation()}>
      <SummaryHistory compact collection="goals" record={row} refresh={refresh} /><Dropdown menu={{ items: [
      { key: 'edit', label: '编辑', onClick: () => { setEditing(row); setOpen(true); } },
      ...(!row.ontology_summary?.recorded ? [{ key: 'ontology-skip', label: row.ontology_summary?.skipped ? '取消跳过 Ontology' : '跳过 Ontology', disabled: skippingId === row.id, onClick: () => toggleOntologySkip(row) }] : []),
      { key: 'archive', label: row.status === 'archived' ? '激活' : '归档', onClick: () => toggle(row) },
      { key: 'delete', label: '删除', danger: true, onClick: () => modal.confirm({ title: '删除该项目？', content: '子项变为独立子项，TODO 和执行记录保留；项目 Tag 会重新匹配。', onOk: () => remove(row) }) },
    ] }} trigger={['click']}><EditButton size="small">操作</EditButton></Dropdown></Space> },
  ];
  return <Space orientation="vertical" style={{ width: '100%' }} size={12}>
    {contextHolder}
    <ProjectTable
      scroll={{ x: 1580 }}
      label="项目表格"
      rows={rows}
      columns={columns}
      extraFilters={PROJECT_EXTRA_FILTERS}
      defaultFilters={defaultFilters}
      renderToolbar={({ filters, setFilter }) => (
        <>
          <EditButton type="primary" onClick={() => { setEditing(null); setOpen(true); }}>新建项目</EditButton>
          <Badge count={conflictCount} size="small" offset={[-2, 2]}>
            <Button onClick={() => setConflictsOpen(true)}>Ontology 冲突总览</Button>
          </Badge>
          <Segmented
            aria-label="项目状态筛选"
            value={projectStatusFilterValue(filters.status)}
            onChange={(mode) => setFilter('status', projectStatusFilterSelection(mode))}
            options={PROJECT_STATUS_FILTER_OPTIONS}
          />
          <div className="project-created-filter" role="group" aria-label="项目创建时间筛选">
            <span className="project-toolbar-label">创建时间</span>
            <DatePicker.RangePicker
              className="project-created-range"
              allowClear
              presets={PROJECT_CREATED_RANGE_PRESETS}
              placeholder={['创建开始日期', '创建结束日期']}
              value={projectCreatedRangePickerValue(filters.created)}
              onChange={(dates) => setFilter('created', projectCreatedRangeSelection(dates))}
            />
          </div>
        </>
      )}
      onRowClick={(row) => openProject(row.id)}
      loading={loading}
      locale={{ emptyText: '还没有项目' }}
      filteredEmptyText="没有符合筛选条件的项目"
    />
    <MdEditDrawer open={open} title={editing ? '编辑项目' : '新建项目'} initial={editing} onCancel={() => setOpen(false)} onOk={save} />
    <OntologyConflictsModal open={conflictsOpen} onClose={() => setConflictsOpen(false)} onOpenProject={(id) => openProject(id, 'ontology')} onOpenInitiative={openInitiative} />
  </Space>;
}

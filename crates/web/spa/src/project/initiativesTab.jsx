import { SummaryHistory } from './summary/history.jsx';
import { peopleColumns } from './people/fields.jsx';
import { EditButton } from '../ui/permissions.jsx';
import { Button, Form, Popconfirm, Select, Space } from 'antd';
import { useState } from 'react';
import { apiDel, apiPatch, apiPost } from '../api.js';
import { MdEditDrawer } from './views/mdDrawer.jsx';
import { ProjectTable, TableText, dateColumn } from './views/projectTable.jsx';
import { TodoProgress } from './views/progress.jsx';
import { flattenInitiatives, projectOptions, searchSelect } from './model/relations.js';
import { progressOf } from './model/catalog.js';
import { err, ok } from '../notice.js';
import { ontologySummarySearchText } from './ontology/model.js';
import { OntologySummaryBadge } from './ontology/summaryBadge.jsx';

export function initiativeColumns({ openInitiative, includeProject = true }) {
  return [
    { title: '子项', key: 'title', ...(includeProject ? { width: 300 } : {}), searchValue: (r) => r.title, render: (_, r) => <Button type="link" className="project-name" onClick={(e) => { e.stopPropagation(); openInitiative(r.id); }}><span className="project-name-full">{r.title}</span></Button> },
    ...(includeProject ? [{ title: '所属项目', key: 'project', width: 380, kind: 'enum', searchValue: (r) => r.goal_title || '未关联', render: (_, r) => <TableText>{r.goal_title}</TableText> }] : []),
    { title: 'TODO 数', key: 'todos', width: 100, kind: 'number', searchValue: (r) => r.progress.total, render: (_, r) => r.progress.total },
    ...peopleColumns(),
    { title: '进度', key: 'progress', width: 170, kind: 'number', searchValue: (r) => r.progress.percent, render: (_, r) => <TodoProgress progress={r.progress} /> },
    { title: 'Ontology 变更', key: 'ontology', width: 180, searchValue: ontologySummarySearchText, render: (_, r) => <OntologySummaryBadge compact summary={r.ontology_summary} /> },
  ];
}
export function InitiativesTab({ overview, loading, refresh, onNotice, openInitiative }) {
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState(null);
  const rows = flattenInitiatives(overview).map((i) => ({ ...i, progress: progressOf(i.todos) }));
  const save = async (values) => {
    try {
      const body = { ...values, goal_id: values.goal_id ?? null };
      if (editing) await apiPatch(`/api/project/initiatives/${encodeURIComponent(editing.id)}`, body);
      else await apiPost('/api/project/initiatives', body);
      setOpen(false); await refresh(); onNotice(ok('子项已保存，TODO 标签已按归属重新匹配')); return true;
    } catch (error) { onNotice(err(error.message)); return false; }
  };
  const remove = async (row) => {
    try { await apiDel(`/api/project/initiatives/${encodeURIComponent(row.id)}`); await refresh(); onNotice(ok('子项已删除')); }
    catch (error) { onNotice(err(error.message)); }
  };
  const columns = [...initiativeColumns({ openInitiative }), { ...dateColumn, width: 170 }, { title: '操作', key: 'actions', width: 180, fixed: 'right', render: (_, row) => <Space onClick={(e) => e.stopPropagation()} wrap size={0}>
    <SummaryHistory compact collection="initiatives" record={row} refresh={refresh} />
    <EditButton type="link" size="small" onClick={() => { setEditing(row); setOpen(true); }}>编辑</EditButton>
    <Popconfirm title="删除该子项？" onConfirm={() => remove(row)}><EditButton danger type="link" size="small" disabled={!!row.todos?.length} title={row.todos?.length ? '先迁移或移除 TODO，再删除子项' : ''}>删除</EditButton></Popconfirm>
  </Space> }];
  return <Space orientation="vertical" style={{ width: '100%' }} size={12}>
    <EditButton type="primary" onClick={() => { setEditing(null); setOpen(true); }}>新建子项</EditButton>
    <ProjectTable scroll={{ x: 1630 }} label="子项表格" rows={rows} columns={columns} onRowClick={(row) => openInitiative(row.id)} loading={loading} locale={{ emptyText: '还没有子项' }} />
    <MdEditDrawer open={open} title={editing ? '编辑子项' : '新建子项'} detailLabel="子项目标" initial={editing}
      extraTop={<><Form.Item name="goal_id" label="所属项目"><Select {...searchSelect} aria-label="goal_id" placeholder="独立子项" options={projectOptions(overview)} /></Form.Item></>}
      onCancel={() => setOpen(false)} onOk={save} />
  </Space>;
}

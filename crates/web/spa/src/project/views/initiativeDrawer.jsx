import { CurrentSummary } from '../summary/view.jsx';
import { ContentSection } from '../summary/section.jsx';
import { PeopleSummary } from '../people/fields.jsx';
import { EditButton } from '../../ui/permissions.jsx';
import { Button, Drawer, Form, Select, Space, Typography } from 'antd';
import { DownOutlined, RightOutlined } from '@ant-design/icons';
import { useEffect, useState } from 'react';
import { apiPatch } from '../../api.js';
import { err, ok } from '../../notice.js';
import { Markdown } from '../markdown.jsx';
import { TodoBoard } from '../board/board.jsx';
import { flattenInitiatives, projectOptions, searchSelect } from '../model/relations.js';
import { progressOf } from '../model/catalog.js';
import { TodoProgress } from './progress.jsx';
import { MdEditDrawer } from './mdDrawer.jsx';
import { UnavailableDetail } from '../navigation/unavailable.jsx';
import { ProjectOntologyPanel } from '../ontology/panel.jsx';
import { OntologySummaryBadge } from '../ontology/summaryBadge.jsx';
import { invalidateRecordDetail, useRecordDetail } from '../useRecordDetail.js';
export function InitiativeDrawer({ initiativeId, overview, overviewError, refresh, onNotice, onClose, openProject, openInitiative, openTodo, active = true }) {
  const baseInitiative = flattenInitiatives(overview).find((i) => i.id === initiativeId);
  const { record: initiative } = useRecordDetail({
    collection: 'initiatives',
    id: active ? initiativeId : null,
    record: baseInitiative,
    needsFetch: Boolean(baseInitiative && baseInitiative.detail_md === undefined && baseInitiative.has_detail_md),
  });
  const [editing, setEditing] = useState(false);
  const [ontologyOpen, setOntologyOpen] = useState(false);
  useEffect(() => { setEditing(false); setOntologyOpen(false); }, [initiativeId]);
  const close = (event) => {
    // dnd-kit cancels at document; Drawer receives the same Escape at window.
    if (event?.key === 'Escape' && event.defaultPrevented) return;
    onClose(event);
  };
  const save = async (values) => {
    try { await apiPatch(`/api/project/initiatives/${encodeURIComponent(initiativeId)}`, { ...values, goal_id: values.goal_id ?? null }); invalidateRecordDetail('initiatives', initiativeId); await refresh(); setEditing(false); onNotice(ok('子项已保存，TODO 标签已重新匹配')); return true; }
    catch (error) { onNotice(err(error.message)); return false; }
  };
  return <Drawer open={active && !!initiativeId} title={`子项 · ${initiative?.title || initiativeId || ''}`} onClose={close} size="100vw" className="project-detail-drawer project-initiative-drawer" destroyOnHidden extra={initiative && <EditButton onClick={() => setEditing(true)}>编辑子项</EditButton>}>
    {initiative ? <div className="project-detail-overview">
      <div className="project-initiative-context">
        <CurrentSummary record={initiative} collection="initiatives" refresh={refresh} />
        <ContentSection key={initiativeId} title="子项目标"><Markdown text={initiative.detail_md} /></ContentSection>
      </div>
      <div className="project-detail-meta">
        <div className="project-detail-people"><Typography.Text type="secondary">所属项目：{initiative.goal_title || '独立子项'}</Typography.Text><PeopleSummary record={initiative} /></div>
        <TodoProgress progress={progressOf(initiative.todos)} />
      </div>
      <section className="project-initiative-ontology" aria-label="Ontology 变更与冲突检查">
        <Space wrap size={8} style={{ marginBottom: ontologyOpen ? 10 : 0 }}>
          <Typography.Title level={5} style={{ margin: 0 }}>Ontology 变更与冲突检查</Typography.Title>
          <OntologySummaryBadge summary={initiative.ontology_summary} />
          <Button type="text" size="small" icon={ontologyOpen ? <DownOutlined /> : <RightOutlined />} aria-expanded={ontologyOpen} onClick={() => setOntologyOpen((v) => !v)}>{ontologyOpen ? '收起' : '展开查看 / 检查冲突'}</Button>
        </Space>
        {ontologyOpen && <ProjectOntologyPanel collection="initiatives" scopeId={initiativeId} scopeTitle={initiative.title} active={active && ontologyOpen} onRefreshOverview={refresh} onNotice={onNotice} onOpenProject={(id) => openProject?.(id, 'ontology')} onOpenInitiative={openInitiative} />}
      </section>
      <section className="project-initiative-board" aria-label="TODO 看板">
        <Typography.Title level={5}>TODO 看板</Typography.Title>
        <TodoBoard key={initiativeId} initiative={initiative} overview={overview} refresh={refresh} onNotice={onNotice} openTodo={openTodo} />
      </section>
    </div> : initiativeId && <UnavailableDetail label="子项" overview={overview} error={overviewError} refresh={refresh} />}
    <MdEditDrawer open={editing} title="编辑子项" detailLabel="子项目标" initial={initiative} onCancel={() => setEditing(false)} onOk={save}
      extraTop={<><Form.Item name="goal_id" label="所属项目"><Select {...searchSelect} aria-label="goal_id" options={projectOptions(overview)} /></Form.Item></>} />
  </Drawer>;
}

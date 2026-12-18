import { Button, Popconfirm, Space, Table, Tag, Typography } from 'antd';
import { actionMeta, ontologyHref, resolvedStatusMeta } from './model.js';

function statusCell(row) {
  const st = resolvedStatusMeta(row.resolved?.status);
  return (
    <Space size={4} wrap>
      <Tag color={st.color}>{st.label}</Tag>
      {row.resolved?.revision_drifted && (
        <Tag color="warning">
          版本变更 v{row.change?.recorded_revision}→v{row.resolved?.current_revision}
        </Tag>
      )}
    </Space>
  );
}

function sourceColumn(collection, onOpenInitiative) {
  if (collection !== 'goals') return [];
  return [
    {
      title: '来源',
      key: 'source',
      width: 170,
      render: (_, row) =>
        row.direct ? (
          <Tag color="blue">本项目直接录入</Tag>
        ) : (
          <Button
            type="link"
            size="small"
            style={{ padding: 0, height: 'auto' }}
            onClick={() => onOpenInitiative?.(row.change?.scope_id)}
          >
            子项 · {row.source_title}
          </Button>
        ),
    },
  ];
}

function opsColumn(canEdit, deletingId, onDelete) {
  if (!canEdit) return [];
  return [
    {
      title: '操作',
      key: 'ops',
      width: 84,
      render: (_, row) =>
        row.direct ? (
          <Popconfirm title="移除这条 Ontology 变更记录？" onConfirm={() => onDelete(row.change.id)}>
            <Button danger type="link" size="small" loading={deletingId === row.change.id}>
              移除
            </Button>
          </Popconfirm>
        ) : (
          <Typography.Text type="secondary">子项维护</Typography.Text>
        ),
    },
  ];
}

const actionColumn = {
  title: '动作',
  key: 'action',
  width: 72,
  render: (_, row) => {
    const m = actionMeta(row.change?.action);
    return <Tag color={m.color}>{m.label}</Tag>;
  },
};

const noteColumn = {
  title: '变更说明',
  key: 'note',
  render: (_, row) => (
    <Typography.Text type={row.change?.note ? undefined : 'secondary'}>
      {row.change?.note || '—'}
    </Typography.Text>
  ),
};

export function ChangedEntitiesTable({
  entities,
  collection,
  canEdit,
  deletingId,
  onDelete,
  onOpenInitiative,
}) {
  const columns = [
    actionColumn,
    {
      title: '实体',
      key: 'entity',
      width: 240,
      render: (_, row) => (
        <Space orientation="vertical" size={2}>
          <Space size={4} wrap>
            <Typography.Text strong>{row.resolved?.name || row.change?.target_id}</Typography.Text>
            {row.resolved?.entity_type_name && <Tag>{row.resolved.entity_type_name}</Tag>}
          </Space>
          <a
            className="project-ontology-link"
            href={ontologyHref('entity')}
            target="_blank"
            rel="noreferrer"
          >
            {row.change?.target_id}
          </a>
        </Space>
      ),
    },
    { title: '本体状态', key: 'status', width: 150, render: (_, row) => statusCell(row) },
    ...sourceColumn(collection, onOpenInitiative),
    noteColumn,
    ...opsColumn(canEdit, deletingId, onDelete),
  ];
  return (
    <section aria-label="变更的实体">
      <Typography.Title level={5} style={{ margin: '0 0 8px' }}>
        变更的实体（{entities.length}）
      </Typography.Title>
      <div className="project-ontology-table-wrap">
        <Table
          size="small"
          pagination={false}
          rowKey={(row) => row.change.id}
          columns={columns}
          dataSource={entities}
          scroll={{ x: 700 }}
          locale={{ emptyText: '本次未录入实体变更' }}
        />
      </div>
    </section>
  );
}

export function ChangedRelationshipsTable({
  relationships,
  collection,
  canEdit,
  deletingId,
  onDelete,
  onOpenInitiative,
}) {
  const columns = [
    actionColumn,
    {
      title: '关系',
      key: 'relationship',
      width: 280,
      render: (_, row) => {
        const r = row.resolved || {};
        const edgeLabel =
          r.source_entity_name && r.target_entity_name
            ? `${r.source_entity_name} → ${r.target_entity_name}`
            : row.change?.target_id;
        return (
          <Space orientation="vertical" size={2}>
            <Space size={4} wrap>
              {r.relationship_type_name && <Tag color="geekblue">{r.relationship_type_name}</Tag>}
              <Typography.Text strong>{edgeLabel}</Typography.Text>
            </Space>
            {r.description && <Typography.Text type="secondary">{r.description}</Typography.Text>}
            <a
              className="project-ontology-link"
              href={ontologyHref('relationship')}
              target="_blank"
              rel="noreferrer"
            >
              {row.change?.target_id}
            </a>
          </Space>
        );
      },
    },
    { title: '本体状态', key: 'status', width: 150, render: (_, row) => statusCell(row) },
    ...sourceColumn(collection, onOpenInitiative),
    noteColumn,
    ...opsColumn(canEdit, deletingId, onDelete),
  ];
  return (
    <section aria-label="变更的关系">
      <Typography.Title level={5} style={{ margin: '0 0 8px' }}>
        变更的关系（{relationships.length}）
      </Typography.Title>
      <div className="project-ontology-table-wrap">
        <Table
          size="small"
          pagination={false}
          rowKey={(row) => row.change.id}
          columns={columns}
          dataSource={relationships}
          scroll={{ x: 740 }}
          locale={{ emptyText: '本次未录入关系变更' }}
        />
      </div>
    </section>
  );
}

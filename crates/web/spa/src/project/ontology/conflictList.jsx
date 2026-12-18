import { Button, Space, Tag, Typography } from 'antd';
import { actionMeta, conflictKindMeta, conflictScopeMeta, conflictSeverityMeta } from './model.js';

export function ScopeJumpLink({ side, onJump }) {
  if (!side) return null;
  const label = side.scope_title || side.scope_id || '未知来源';
  const clickable = Boolean(
    onJump && side.scope_id && (side.scope_type === 'project' || side.scope_type === 'initiative'),
  );
  return (
    <Space size={4} wrap>
      <Tag>{side.scope_type === 'initiative' ? '子项' : '项目'}</Tag>
      {clickable ? (
        <Button
          type="link"
          size="small"
          style={{ padding: 0, height: 'auto' }}
          onClick={() => onJump(side)}
        >
          {label}
        </Button>
      ) : (
        <Typography.Text>{label}</Typography.Text>
      )}
      {side.scope_type === 'initiative' && side.goal_title && (
        <Typography.Text type="secondary">（{side.goal_title}）</Typography.Text>
      )}
      {side.archived && <Tag>已归档</Tag>}
    </Space>
  );
}

export function ConflictList({ conflicts, showLocalScope = false, onJump }) {
  return (
    <div className="project-ontology-conflict-list">
      {conflicts.map((item) => {
        const sev = conflictSeverityMeta(item.severity);
        const kind = conflictKindMeta(item.kind);
        const scope = conflictScopeMeta(item.relation_scope);
        const localAct = actionMeta(item.local?.action);
        const remoteAct = actionMeta(item.remote?.action);
        return (
          <div key={item.id} className="project-ontology-conflict-item">
            <Space size={4} wrap>
              <Tag color={sev.color}>{sev.label}</Tag>
              <Tag color={kind.color}>{kind.label}</Tag>
              <Tag color={scope.color}>{scope.label}</Tag>
              <Typography.Text strong>{item.summary}</Typography.Text>
            </Space>
            <div className="project-ontology-conflict-sides">
              <Space size={6} wrap>
                {showLocalScope ? (
                  <ScopeJumpLink side={item.local} onJump={onJump} />
                ) : (
                  <Typography.Text type="secondary">本侧：</Typography.Text>
                )}
                <Tag color={localAct.color}>{localAct.label}</Tag>
                <Typography.Text>{item.local?.target_name || item.local?.target_id}</Typography.Text>
              </Space>
              <Space size={6} wrap>
                {!showLocalScope && <Typography.Text type="secondary">冲突侧：</Typography.Text>}
                <ScopeJumpLink side={item.remote} onJump={onJump} />
                <Tag color={remoteAct.color}>{remoteAct.label}</Tag>
                <Typography.Text>{item.remote?.target_name || item.remote?.target_id}</Typography.Text>
              </Space>
            </div>
            {item.via_relationship && (
              <Typography.Text type="secondary" className="project-ontology-conflict-meta">
                连接关系：[{item.via_relationship.relationship_type_name || '关系'}]{' '}
                {item.via_relationship.source_entity_name || item.via_relationship.source_entity_id} →{' '}
                {item.via_relationship.target_entity_name || item.via_relationship.target_entity_id}
              </Typography.Text>
            )}
          </div>
        );
      })}
    </div>
  );
}

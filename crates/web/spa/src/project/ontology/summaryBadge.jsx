import { Space, Tag, Typography } from 'antd';
import { normalizeSummary } from './model.js';

export function OntologySummaryBadge({ summary, onClick, compact = false }) {
  const s = normalizeSummary(summary);
  if (!s.recorded) {
    return <Typography.Text type="secondary" className="project-ontology-empty-badge">未录入</Typography.Text>;
  }
  const conflictColor = s.high_conflict_count > 0 ? 'error' : 'warning';
  const content = (
    <Space size={4} wrap className="project-ontology-summary-badge">
      <Tag color="default">
        {compact ? `${s.entity_count}实/${s.relationship_count}关` : `${s.entity_count} 实体 · ${s.relationship_count} 关系`}
      </Tag>
      {s.has_conflicts ? (
        <Tag color={conflictColor}>冲突 {s.conflict_count}</Tag>
      ) : (
        <Tag color="success">无冲突</Tag>
      )}
    </Space>
  );
  if (!onClick) return content;
  return (
    <span
      role="button"
      tabIndex={0}
      className="project-ontology-badge-btn"
      onClick={(e) => {
        e.stopPropagation();
        onClick(e);
      }}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          e.stopPropagation();
          onClick(e);
        }
      }}
    >
      {content}
    </span>
  );
}

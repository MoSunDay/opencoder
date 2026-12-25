import { Space, Tag, Typography } from 'antd';
import { normalizeSummary } from './model.js';

export function OntologySummaryBadge({ summary, onClick }) {
  const s = normalizeSummary(summary);
  const conflictColor = s.high_conflict_count > 0 ? 'error' : 'warning';
  const content = s.recorded ? (
    <Space size={4} wrap className="project-ontology-summary-badge">
      <Tag color="default">{`${s.entity_count}实体`}</Tag>
      {s.has_conflicts ? (
        <Tag color={conflictColor}>冲突 {s.conflict_count}</Tag>
      ) : (
        <Tag color="success">无冲突</Tag>
      )}
    </Space>
  ) : s.skipped ? (
    <Tag color="default" className="project-ontology-skipped-badge">已跳过</Tag>
  ) : (
    <Typography.Text type="secondary" className="project-ontology-empty-badge">未录入</Typography.Text>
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

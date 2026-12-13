// chat/chatToolbar.jsx — 会话页轻量顶栏（纯展示组件，无 class）。
//
// 桌面端：左置模式/角色切换，右置低噪声 ghost 辅助入口（模型/子任务/审阅/转 TODO/启动配置）。
// 移动端：收纳进底部快捷设置 Bottom Sheet，主屏幕零冗余工具条。
import { Button, Segmented, Select, Tag, Tooltip, Typography } from 'antd';
import { InfoCircleOutlined } from '@ant-design/icons';
import { EditButton } from '../ui/permissions.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';

const { Text } = Typography;

export const CHAT_MODE_OPTIONS = [
  { label: 'Operator 模式', value: 'operator' },
  { label: 'Agent 模式', value: 'agent' },
];

export const RUN_MODE_TEXT = '在远端节点上加载所选 Agent 的描述、技能和工具执行';

export function ChatToolbar({
  showMode,
  modeKind,
  onModeChange,
  sessionAgent,
  agents,
  selectedAgent,
  canEdit,
  onAgentChange,
  hasNode,
  onOpenModel,
  onOpenSubtasks,
  subtaskCount = 0,
  onOpenReview,
  onOpenPromoteTodo,
  sessionId,
  busy,
  onOpenLaunch,
}) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const agentInfo = [RUN_MODE_TEXT, selectedAgent?.description].filter(Boolean).join('\n');

  return (
    <div className="oc-chat-toolbar">
      <div className="oc-chat-toolbar-primary">
        {showMode ? (
          <Segmented
            aria-label="会话模式"
            size="small"
            value={modeKind}
            options={CHAT_MODE_OPTIONS}
            onChange={onModeChange}
          />
        ) : null}
        {modeKind === 'agent' ? (
          <Select
            aria-label="执行 Agent"
            size="small"
            value={sessionAgent || undefined}
            placeholder={agents.length ? '选择执行 Agent' : '暂无可用 Agent'}
            options={agents.map((agent) => ({
              value: agent.name,
              label: agent.name,
              title: agent.description || agent.name,
            }))}
            optionRender={({ data }) => (
              <div>
                <div>{data.label}</div>
                {data.title && <Text type="secondary" style={{ fontSize: 12 }}>{data.title}</Text>}
              </div>
            )}
            disabled={!canEdit}
            onChange={onAgentChange}
            style={{ minWidth: 150 }}
          />
        ) : null}
        {hasNode && modeKind !== 'agent' ? (
          <Tooltip title="Ctrl+T 切换 act / plan · Shift+Tab 在 plan 下保留计划并执行">
            <Segmented
              aria-label="agent 切换"
              size="small"
              value={sessionAgent}
              options={[{ label: 'act', value: 'act' }, { label: 'plan', value: 'plan' }]}
              disabled={!canEdit}
              onChange={onAgentChange}
            />
          </Tooltip>
        ) : null}
        {hasNode && modeKind === 'agent' && selectedAgent ? (
          narrow ? (
            <Tooltip title={<span style={{ whiteSpace: 'pre-line' }}>{agentInfo}</span>} trigger="click">
              <Button
                className="oc-chat-toolbar-info"
                aria-label="运行说明"
                type="text"
                size="small"
                shape="circle"
                icon={<InfoCircleOutlined />}
              />
            </Tooltip>
          ) : (
            <Tooltip title={RUN_MODE_TEXT}>
              <Tag aria-label="selected-agent-run-mode" style={{ marginInlineEnd: 0 }}>
                远端宿主机
              </Tag>
            </Tooltip>
          )
        ) : null}
        {hasNode && modeKind === 'agent' && selectedAgent?.description && !narrow ? (
          <Text type="secondary" ellipsis={{ tooltip: selectedAgent.description }} style={{ maxWidth: 320, fontSize: 12 }}>
            {selectedAgent.description}
          </Text>
        ) : null}
      </div>

      {hasNode ? (
        <div className="oc-chat-toolbar-actions">
          <Button size="small" className="oc-chat-tool-btn" disabled={!canEdit || !sessionId} onClick={onOpenModel}>
            模型
          </Button>
          {onOpenSubtasks ? (
            <Button
                            size="small"
              className={`oc-chat-tool-btn${subtaskCount > 0 ? ' oc-chat-tool-btn--active' : ''}`}
              disabled={!sessionId}
              onClick={onOpenSubtasks}
            >
              {subtaskCount > 0 ? `子任务 ${subtaskCount}` : '子任务'}
            </Button>
          ) : null}
          {onOpenReview ? (
            <Button
                            size="small"
              className={`oc-chat-tool-btn${sessionAgent === 'plan' ? ' oc-chat-tool-btn--plan' : ''}`}
              onClick={onOpenReview}
            >
              {sessionAgent === 'plan' ? '审阅计划' : '审阅'}
            </Button>
          ) : null}
          {onOpenPromoteTodo && canEdit ? (
            <Button size="small" className="oc-chat-tool-btn" onClick={onOpenPromoteTodo}>
              转 TODO
            </Button>
          ) : null}
          {modeKind === 'operator' ? (
            <EditButton size="small" className="oc-chat-tool-btn" disabled={!!sessionId || busy} onClick={onOpenLaunch}>
              启动配置
            </EditButton>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

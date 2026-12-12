// chat/chatToolbar.jsx — 会话页头部工具条（纯展示组件，无 class）。
//
// 从 chat.jsx 的 ChatPanel 抽出：模式切换、执行 Agent（Agent 模式）或内置角色
// 切换（Operator 模式）、运行说明，以及「模型」「启动配置」入口。桌面
// （≥768px）的 DOM 结构 / className / 内联样式与抽出前逐字一致；窄屏
// （ui/useMediaQuery.js::NARROW_SCREEN_QUERY）把「远端宿主机」Tag 与 Agent
// 描述收进一枚说明按钮的 Tooltip（点击弹出，适配触屏），给控件让出宽度。
// 触屏下按钮的最小高度由 app.css 的 `@media (pointer: coarse)` 规则负责。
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
    <div className="oc-chat-toolbar" style={{ display: 'flex', alignItems: 'center', flexWrap: 'wrap', gap: 8, marginBottom: 12 }}>
      {showMode ? <Segmented
        aria-label="会话模式"
        size="small"
        value={modeKind}
        options={CHAT_MODE_OPTIONS}
        onChange={onModeChange}
      /> : null}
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
          disabled={!canEdit} onChange={onAgentChange}
          style={{ minWidth: 150 }}
        />
      ) : null}
      {hasNode ? (
        <>
          {modeKind !== 'agent' ? <Segmented
            aria-label="agent 切换"
            size="small"
            value={sessionAgent}
            options={[{ label: 'act', value: 'act' }, { label: 'plan', value: 'plan' }]}
            disabled={!canEdit} onChange={onAgentChange}
          /> : null}
          {modeKind === 'agent' && selectedAgent ? (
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
          {modeKind === 'agent' && selectedAgent?.description && !narrow ? (
            <Text type="secondary" ellipsis={{ tooltip: selectedAgent.description }} style={{ maxWidth: 360 }}>
              {selectedAgent.description}
            </Text>
          ) : null}
          <Button size="small" disabled={!canEdit || !sessionId} onClick={onOpenModel}>模型</Button>
          {onOpenSubtasks ? (
            <Button size="small" disabled={!sessionId} onClick={onOpenSubtasks}>
              {subtaskCount > 0 ? `子任务 ${subtaskCount}` : '子任务'}
            </Button>
          ) : null}
          {onOpenReview ? (
            <Button size="small" onClick={onOpenReview}>
              {sessionAgent === 'plan' ? '审阅计划' : '审阅'}
            </Button>
          ) : null}
          {onOpenPromoteTodo && canEdit ? (
            <Button size="small" onClick={onOpenPromoteTodo}>转 TODO</Button>
          ) : null}
          {modeKind === 'operator' && <EditButton size="small" disabled={!!sessionId || busy} onClick={onOpenLaunch}>启动配置</EditButton>}
        </>
      ) : null}
    </div>
  );
}

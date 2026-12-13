// chat/chatToolbar.jsx — 会话页极简 TUI 顶栏（纯展示组件，无 class）。
//
// 仅保留 Operator 链路必需控制：
//   左：任务栏展开按钮（任务栏收起时显示）+ 执行节点选择 + act / plan 切换；
//   右：全屏聚焦按钮（关闭外层平台顶栏与平台导航栏，保留会话任务栏并支持收起）。
import { Button, Segmented, Select, Tooltip } from 'antd';
import { FullscreenExitOutlined, FullscreenOutlined, MenuUnfoldOutlined } from '@ant-design/icons';
import { explicitNodeOptions } from '../fleet/model.js';

export function ChatToolbar({
  nodes = [],
  nodeSel = null,
  onNodeChange,
  nodeSelectRef,
  nodeDisabled = false,
  sessionAgent,
  canEdit,
  onAgentChange,
  hasNode,
  sidebarCollapsed = false,
  onToggleSidebar,
  dialogCount = 0,
  hasRunningDialogs = false,
  fullscreen = false,
  onToggleFullscreen,
  showFullscreenButton = true,
}) {
  const nodeOptions = explicitNodeOptions(nodes, 'operator');

  return (
    <div className="oc-chat-toolbar">
      <div className="oc-chat-toolbar-primary">
        {sidebarCollapsed && onToggleSidebar && showFullscreenButton ? (
          <Tooltip title="展开任务栏">
            <Button
              size="small"
              className="oc-chat-tool-btn oc-chat-sidebar-expand-btn"
              aria-label="展开任务栏"
              icon={<MenuUnfoldOutlined aria-hidden="true" />}
              onClick={onToggleSidebar}
            >
              {dialogCount > 0 ? `会话 ${dialogCount}` : null}
              {hasRunningDialogs ? <span className="oc-dialog-running-dot" aria-hidden="true" /> : null}
            </Button>
          </Tooltip>
        ) : null}
        <Select
          ref={nodeSelectRef}
          aria-label="执行节点"
          placeholder="请选择执行节点"
          disabled={nodeDisabled}
          size="small"
          className="oc-chat-node-select"
          value={nodeSel || undefined}
          onChange={onNodeChange}
          options={nodeOptions}
          showSearch
          optionFilterProp="label"
        />
        {hasNode ? (
          <Tooltip title="Ctrl+T 切换 act / plan · Shift+Tab 保留计划并执行">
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
      </div>

      {showFullscreenButton && onToggleFullscreen ? (
        <div className="oc-chat-toolbar-actions">
          <Tooltip title={fullscreen ? '退出全屏聚焦' : '全屏聚焦（隐藏平台导航，保留任务栏）'}>
            <Button
              size="small"
              className={`oc-chat-tool-btn oc-chat-fullscreen-btn${fullscreen ? ' oc-chat-tool-btn--active' : ''}`}
              aria-label={fullscreen ? '退出全屏' : '全屏显示'}
              aria-pressed={fullscreen}
              icon={fullscreen ? <FullscreenExitOutlined aria-hidden="true" /> : <FullscreenOutlined aria-hidden="true" />}
              onClick={onToggleFullscreen}
            >
              {fullscreen ? '退出全屏' : '全屏'}
            </Button>
          </Tooltip>
        </div>
      ) : null}
    </div>
  );
}

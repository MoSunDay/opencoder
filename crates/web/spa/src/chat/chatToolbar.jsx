// chat/chatToolbar.jsx — 会话页极简 TUI 顶栏（纯展示组件，严禁 class）。
//
// 仅保留 Operator 链路必需控制：
//   左：任务栏展开按钮（任务栏收起时显示）+ 具体 Operator 选择器（按节点分组）+ act / plan 切换；
//   右：全屏聚焦按钮（关闭外层平台顶栏与平台导航栏，保留会话任务栏并支持收起）。
import { Button, Segmented, Select, Tooltip } from 'antd';
import { FullscreenExitOutlined, FullscreenOutlined, MenuUnfoldOutlined } from '@ant-design/icons';
import {
  buildOperatorSelectGroups,
  egressBadgeFor,
  formatOperatorTriggerLabel,
  mergeOperatorGroups,
  roleBadgeFor,
} from './operatorSelectModel.js';

function OperatorOptionRow({ operator }) {
  if (!operator) return null;
  const roleBadge = roleBadgeFor(operator.role);
  const netBadge = egressBadgeFor(operator.egress_mode);
  const labelText = operator.name || operator.linux_username || operator.id;
  return (
    <div className="oc-op-option" data-operator-id={operator.id} data-operator-role={operator.role} data-node-id={operator.node_id} data-node-name={operator.node_name}>
      <span className="oc-op-option-name">{labelText}</span>
      <span className="oc-op-option-badges">
        <span className={`oc-op-badge oc-op-badge--${roleBadge.tone}`}>{roleBadge.label}</span>
        <span className={`oc-op-net oc-op-net--${netBadge.tone}`}>{netBadge.label}</span>
        {operator.enabled === false ? <span className="oc-op-status oc-op-status--disabled">已停用</span> : null}
        {operator.health_error ? <span className="oc-op-status oc-op-status--err">异常</span> : null}
      </span>
    </div>
  );
}

function OperatorTriggerLabel({ operator, fallbackLabel }) {
  if (!operator) return fallbackLabel || null;
  const isRoot = operator.role === 'root';
  return (
    <span className="oc-op-trigger-label">
      <span className="oc-op-trigger-text">{formatOperatorTriggerLabel(operator)}</span>
      {isRoot ? <span className="oc-op-trigger-root">root</span> : null}
    </span>
  );
}

export function ChatToolbar({
  nodes = [],
  nodeSel = null,
  onNodeChange,
  operatorSelectGroups = null,
  operators = null,
  operatorSel = null,
  selectedOperator = null,
  onOperatorChange,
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
  const selectGroups = operatorSelectGroups
    || buildOperatorSelectGroups(mergeOperatorGroups([], nodes), nodes);
  const activeOpId = operatorSel || (nodeSel ? `op-root-${nodeSel}` : undefined);
  const resolvedSelected = selectedOperator
    || (Array.isArray(operators) ? operators.find((op) => op.id === activeOpId) : null);

  const handleSelectChange = (nextOpId) => {
    if (onOperatorChange) {
      onOperatorChange(nextOpId);
      return;
    }
    if (onNodeChange) {
      const target = (Array.isArray(operators) ? operators : []).find((op) => op.id === nextOpId);
      onNodeChange(target?.node_id || String(nextOpId || '').replace(/^op-root-/, '') || null);
    }
  };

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
          aria-label="选择 Operator"
          placeholder="请选择 Operator"
          disabled={nodeDisabled}
          size="small"
          className="oc-chat-operator-select oc-chat-node-select"
          classNames={{ popup: { root: 'oc-chat-operator-dropdown' } }}
          popupMatchSelectWidth={false}
          value={activeOpId || undefined}
          onChange={handleSelectChange}
          options={selectGroups}
          optionRender={(opt) => (
            opt?.data?.operator
              ? <OperatorOptionRow operator={opt.data.operator} />
              : opt?.label
          )}
          labelRender={(item) => (
            <OperatorTriggerLabel operator={resolvedSelected} fallbackLabel={item?.label} />
          )}
          showSearch
          filterOption={(input, option) => {
            const q = String(input || '').trim().toLowerCase();
            if (!q) return true;
            const hay = option?.searchText || String(option?.label || '').toLowerCase();
            return hay.includes(q);
          }}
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

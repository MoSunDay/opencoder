// chat/chatToolbar.jsx — 节点/Operator 选择器与移动端快捷设置面板入口（纯展示组件，严禁 class）。
//
// 桌面端：Operator 选择器与全屏按钮直接位于任务侧栏（DialogSidebar），信息展示区顶部完全无顶栏；
// 移动端：底部快捷设置抽屉复用 ChatToolbar 呈现 Operator 选择器（act/plan 统一在输入框底部状态栏/快捷条切换）。
import { Select } from 'antd';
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
    <div
      className="oc-op-option"
      data-operator-id={operator.id}
      data-operator-role={operator.role}
      data-node-id={operator.node_id}
      data-node-name={operator.node_name}
    >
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
    <span className="oc-op-trigger">
      <span className="oc-op-trigger-text">{formatOperatorTriggerLabel(operator)}</span>
      {isRoot ? <span className="oc-op-trigger-root">root</span> : null}
    </span>
  );
}

export function OperatorSelect({
  nodes = [],
  nodeSel,
  onNodeChange,
  operatorSelectGroups = null,
  operators = [],
  operatorSel = null,
  selectedOperator = null,
  onOperatorChange,
  nodeSelectRef,
  nodeDisabled = false,
  className = '',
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
    <Select
      ref={nodeSelectRef}
      aria-label="选择 Operator"
      placeholder="请选择 Operator"
      disabled={nodeDisabled}
      size="small"
      className={['oc-chat-operator-select', 'oc-chat-node-select', className].filter(Boolean).join(' ')}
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
  );
}

export function ChatToolbar(props) {
  return (
    <div className="oc-chat-toolbar">
      <div className="oc-chat-toolbar-primary">
        <OperatorSelect {...props} />
      </div>
    </div>
  );
}

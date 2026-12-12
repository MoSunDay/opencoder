import { EditButton } from './ui/permissions.jsx';
import { ClearOutlined, DeleteOutlined, PlusOutlined } from '@ant-design/icons';
import { Conversations } from '@ant-design/x';
import { Select, Spin, Tag } from 'antd';
import { dialogsToItems } from './conversationItems.js';
import { explicitNodeOptions } from './fleet/model.js';

// `embedded`: the same content filling a host surface (the narrow-screen
// Drawer in chat/chatMobileNav.jsx) — no fixed width, border or inset of its
// own. Without it the desktop inline shell renders exactly as before.
export function DialogSidebar({
  nodes,
  nodeSel,
  nodeKind,
  onNodeChange,
  onNewDialog,
  nodeSelectRef,
  dialogs,
  activeKey,
  onActiveChange,
  onDelete,
  onDeleteAll,
  runningIds,
  loading,
  disabled,
  embedded = false,
}) {
  // 节点下拉按创建模式过滤可执行节点（Operator 模式 'operator'，Agent 模式
  // 'agent'）；未传 kind 时保持旧缺省，兼容既有调用。
  const nodeOptions = explicitNodeOptions(nodes, nodeKind || 'operator');
  const baseItems = dialogsToItems(dialogs);
  const items = runningIds && runningIds.size > 0
    ? baseItems.map((item) => (runningIds.has(item.key) ? {
      ...item,
      icon: <span className="oc-dialog-running-dot" aria-hidden="true" />,
      label: (
        <span className="oc-dialog-item-label">
          <span className="oc-dialog-item-title">{item.label}</span>
          <Tag color="processing" className="oc-dialog-running-tag" style={{ marginInlineEnd: 0 }}>运行中</Tag>
        </span>
      ),
    } : item))
    : baseItems;
  const shellStyle = embedded
    ? { width: '100%', flex: '1 1 auto', display: 'flex', flexDirection: 'column', minHeight: 0 }
    : {
      width: 264,
      flexShrink: 0,
      display: 'flex',
      flexDirection: 'column',
      minHeight: 0,
      borderRight: '1px solid var(--oc-border)',
      paddingRight: 16,
    };

  return (
    <div className="oc-chat-sidebar" style={shellStyle}>
      <Select
        ref={nodeSelectRef}
        aria-label="执行节点"
        placeholder="请选择执行节点"
        disabled={disabled}
        style={{ width: '100%', marginBottom: 8 }}
        size="small"
        value={nodeSel || undefined}
        onChange={onNodeChange}
        options={nodeOptions}
        showSearch
        optionFilterProp="label"
      />
      <EditButton
        type="primary"
        block
        size="small"
        className="oc-chat-new-btn"
        icon={<PlusOutlined aria-hidden="true" />}
        disabled={!onNewDialog || !nodeSel}
        onClick={onNewDialog}
        style={{ marginBottom: 12 }}
      >
        新建对话
      </EditButton>
      <div style={{ flex: 1, minHeight: 0, overflow: 'auto' }}>
        <Spin spinning={loading}>
          <Conversations
            items={items}
            activeKey={activeKey}
            onActiveChange={onActiveChange}
            menu={onDelete ? (item) => ({
              items: [{ key: 'delete', danger: true, icon: <DeleteOutlined />, label: '删除' }],
              onClick: ({ key }) => { if (key === 'delete') onDelete?.(item.key); },
            }) : undefined}
          />
        </Spin>
      </div>
      <EditButton
        danger
        block
        size="small"
        icon={<ClearOutlined />}
        disabled={!onDeleteAll || disabled || !dialogs.length}
        onClick={onDeleteAll}
        style={{ marginTop: 12 }}
      >
        删除全部会话
      </EditButton>
    </div>
  );
}

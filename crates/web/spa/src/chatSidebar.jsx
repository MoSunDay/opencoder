import { EditButton } from './ui/permissions.jsx';
import { ClearOutlined, DeleteOutlined, FormOutlined } from '@ant-design/icons';
import { Conversations } from '@ant-design/x';
import { Select, Spin, Tag, Tooltip } from 'antd';
import { dialogsToItems } from './conversationItems.js';
import { explicitNodeOptions } from './fleet/model.js';

// `embedded`: the same content filling a host surface (the narrow-screen
// Drawer in chat/chatMobileNav.jsx) — no fixed width, border or inset of its
// own. Submitting a prompt naturally creates a new session, so no prominent
// "+ 新建对话" button clutters the sidebar; while viewing an existing session,
// a subtle header icon (or `/new`) returns to the blank composer.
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

  return (
    <div className={`oc-chat-sidebar${embedded ? ' oc-chat-sidebar--embedded' : ''}`}>
      <div className="oc-chat-sidebar-node">
        <Select
          ref={nodeSelectRef}
          aria-label="执行节点"
          placeholder="请选择执行节点"
          disabled={disabled}
          style={{ width: '100%' }}
          size="small"
          value={nodeSel || undefined}
          onChange={onNodeChange}
          options={nodeOptions}
          showSearch
          optionFilterProp="label"
        />
      </div>

      <div className="oc-chat-sidebar-section">
        <span className="oc-chat-sidebar-section-title">
          会话列表
          <span className="oc-chat-sidebar-count">{dialogs.length}</span>
        </span>
        {activeKey && onNewDialog && nodeSel ? (
          <Tooltip title="开启新任务（/new）">
            <EditButton
              type="text"
              size="small"
              aria-label="回到新任务"
              className="oc-chat-reset-draft-btn"
              icon={<FormOutlined aria-hidden="true" />}
              onClick={onNewDialog}
            />
          </Tooltip>
        ) : null}
      </div>

      <div className="oc-chat-sidebar-list">
        <Spin spinning={loading}>
          {items.length > 0 ? (
            <Conversations
              items={items}
              activeKey={activeKey}
              onActiveChange={onActiveChange}
              menu={onDelete ? (item) => ({
                items: [{ key: 'delete', danger: true, icon: <DeleteOutlined />, label: '删除' }],
                onClick: ({ key }) => { if (key === 'delete') onDelete?.(item.key); },
              }) : undefined}
            />
          ) : !loading ? (
            <div className="oc-chat-sidebar-empty">
              {nodeSel ? '提交任务后自动创建会话' : '选择节点后显示历史会话'}
            </div>
          ) : null}
        </Spin>
      </div>

      <div className="oc-chat-sidebar-footer">
        <EditButton
          type="text"
          danger={dialogs.length > 0}
          block
          size="small"
          className="oc-chat-clear-all-btn"
          icon={<ClearOutlined />}
          disabled={!onDeleteAll || disabled || !dialogs.length}
          onClick={onDeleteAll}
        >
          删除全部会话
        </EditButton>
      </div>
    </div>
  );
}

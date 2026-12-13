import { memo } from 'react';
import { EditButton } from './ui/permissions.jsx';
import {
  ClearOutlined,
  DeleteOutlined,
  FormOutlined,
  FullscreenExitOutlined,
  FullscreenOutlined,
  MenuFoldOutlined,
} from '@ant-design/icons';
import { Conversations } from '@ant-design/x';
import { Button, Spin, Tag, Tooltip } from 'antd';
import { dialogsToItems } from './conversationItems.js';

// Session/task-history sidebar (desktop inline column or mobile left Drawer).
// Desktop hosts the Operator selector at the top and the fullscreen/collapse
// actions in the header so the message transcript area has zero top bar.
export const DialogSidebar = memo(function DialogSidebar({
  nodeSel,
  onNewDialog,
  onCollapse,
  fullscreen = false,
  onToggleFullscreen,
  renderOperatorSelect,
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
      {!embedded && renderOperatorSelect ? (
        <div className="oc-chat-sidebar-operator">
          {renderOperatorSelect()}
        </div>
      ) : null}

      <div className="oc-chat-sidebar-section">
        <span className="oc-chat-sidebar-section-title">
          会话列表
          <span className="oc-chat-sidebar-count">{dialogs.length}</span>
        </span>
        <span className="oc-chat-sidebar-section-actions">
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
          {!embedded && onToggleFullscreen ? (
            <Tooltip title={fullscreen ? '退出全屏聚焦' : '全屏聚焦（隐藏平台导航，保留任务栏）'}>
              <Button
                type="text"
                size="small"
                aria-label={fullscreen ? '退出全屏' : '全屏显示'}
                aria-pressed={fullscreen}
                className={`oc-chat-sidebar-fs-btn oc-chat-fullscreen-btn${fullscreen ? ' oc-chat-tool-btn--active' : ''}`}
                icon={fullscreen ? <FullscreenExitOutlined aria-hidden="true" /> : <FullscreenOutlined aria-hidden="true" />}
                onClick={onToggleFullscreen}
              />
            </Tooltip>
          ) : null}
          {!embedded && onCollapse ? (
            <Tooltip title="收起任务栏">
              <Button
                type="text"
                size="small"
                aria-label="收起任务栏"
                className="oc-chat-sidebar-collapse-btn"
                icon={<MenuFoldOutlined aria-hidden="true" />}
                onClick={onCollapse}
              />
            </Tooltip>
          ) : null}
        </span>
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
});

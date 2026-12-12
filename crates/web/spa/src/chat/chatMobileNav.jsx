// chat/chatMobileNav.jsx — 会话页侧栏的响应式外壳（纯函数组件，无 class）。
//
// ≥768px：原样输出内联侧栏 DialogSidebar——DOM、className 与内联样式同拆分前
//         的 chat.jsx 逐字一致（桌面渲染不变）。
// ≤767px（ui/useMediaQuery.js::NARROW_SCREEN_QUERY，与 app.css 断点同源）：
//         内联侧栏退场，页首留「会话 N」触发按钮与显式「新建对话」入口，
//         点开左侧 Drawer（宽 min(86vw, 340px)、高 100dvh、body 零内边距）装
//         同一份 DialogSidebar（节点选择 + 新建对话 + 会话列表 + 删除全部）；
//         选中会话或新建对话即关抽屉并照常走回调。宽度回到桌面时抽屉自动收起，
//         下次窄屏从关闭态重新开始。
import { useEffect, useState } from 'react';
import { Button, Drawer } from 'antd';
import { MessageOutlined, PlusOutlined } from '@ant-design/icons';
import { DialogSidebar } from '../chatSidebar.jsx';
import { EditButton } from '../ui/permissions.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';

export function ChatSidebar({
  onActiveChange,
  onNewDialog,
  openDrawerSignal = 0,
  runningIds,
  dialogs,
  ...rest
}) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const [open, setOpen] = useState(false);
  // Back on a desktop width the drawer must not linger: the next narrow
  // pass starts closed.
  useEffect(() => {
    if (!narrow) setOpen(false);
  }, [narrow]);
  // External request to open the node/session drawer (e.g. offline node switch CTA).
  useEffect(() => {
    if (narrow && openDrawerSignal > 0) setOpen(true);
  }, [narrow, openDrawerSignal]);
  if (!narrow) {
    return (
      <DialogSidebar
        dialogs={dialogs}
        runningIds={runningIds}
        onActiveChange={onActiveChange}
        onNewDialog={onNewDialog}
        {...rest}
      />
    );
  }
  const count = Array.isArray(dialogs) ? dialogs.length : 0;
  const pick = (sid) => {
    setOpen(false);
    onActiveChange?.(sid);
  };
  const startNew = () => {
    setOpen(false);
    onNewDialog?.();
  };
  return (
    <div className="oc-chat-sidebar-mobile">
      <Button
        className={`oc-chat-sidebar-trigger${runningIds && runningIds.size > 0 ? ' oc-chat-sidebar-trigger--running' : ''}`}
        icon={<MessageOutlined aria-hidden="true" />}
        onClick={() => setOpen(true)}
      >
        会话 {count}
        {runningIds && runningIds.size > 0 ? <span className="oc-dialog-running-dot" aria-hidden="true" /> : null}
      </Button>
      <EditButton
        type="primary"
        className="oc-chat-new-btn oc-chat-new-btn-mobile"
        icon={<PlusOutlined aria-hidden="true" />}
        disabled={!onNewDialog || !rest.nodeSel}
        onClick={startNew}
      >
        新建对话
      </EditButton>
      <Drawer
        rootClassName="oc-chat-drawer"
        placement="left"
        size="min(86vw, 340px)"
        title={`会话 ${count}`}
        open={open}
        onClose={() => setOpen(false)}
        destroyOnHidden
      >
        <div className="oc-chat-drawer-body">
          <DialogSidebar
            embedded
            dialogs={dialogs}
            runningIds={runningIds}
            onActiveChange={pick}
            onNewDialog={startNew}
            {...rest}
          />
        </div>
      </Drawer>
    </div>
  );
}

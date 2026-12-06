// chat/chatMobileNav.jsx — 会话页侧栏的响应式外壳（纯函数组件，无 class）。
//
// ≥768px：原样输出内联侧栏 DialogSidebar——DOM、className 与内联样式同拆分前
//         的 chat.jsx 逐字一致（桌面渲染不变）。
// ≤767px（ui/useMediaQuery.js::NARROW_SCREEN_QUERY，与 app.css 断点同源）：
//         内联侧栏退场，页首留一枚「会话 N」触发按钮（N = 当前节点的会话数），
//         点开左侧 Drawer（宽 min(86vw, 340px)、高 100dvh、body 零内边距）装
//         同一份 DialogSidebar（节点选择 + 会话列表 + 删除全部）；选中会话即
//         关抽屉并照常走 onActiveChange。宽度回到桌面时抽屉自动收起，下次
//         窄屏从关闭态重新开始。
import { useEffect, useState } from 'react';
import { Button, Drawer } from 'antd';
import { MessageOutlined } from '@ant-design/icons';
import { DialogSidebar } from '../chatSidebar.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';

export function ChatSidebar({ onActiveChange, dialogs, ...rest }) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const [open, setOpen] = useState(false);
  // Back on a desktop width the drawer must not linger: the next narrow
  // pass starts closed.
  useEffect(() => {
    if (!narrow) setOpen(false);
  }, [narrow]);
  if (!narrow) {
    return <DialogSidebar dialogs={dialogs} onActiveChange={onActiveChange} {...rest} />;
  }
  const count = Array.isArray(dialogs) ? dialogs.length : 0;
  const pick = (sid) => {
    setOpen(false);
    onActiveChange?.(sid);
  };
  return (
    <div className="oc-chat-sidebar-mobile">
      <Button
        className="oc-chat-sidebar-trigger"
        icon={<MessageOutlined aria-hidden="true" />}
        onClick={() => setOpen(true)}
      >
        会话 {count}
      </Button>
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
          <DialogSidebar embedded dialogs={dialogs} onActiveChange={pick} {...rest} />
        </div>
      </Drawer>
    </div>
  );
}

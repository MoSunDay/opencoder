// chat/chatMobileNav.jsx — 会话页侧栏与移动端沉浸式单行顶栏外壳（纯函数组件，无 class）。
//
// ≥768px：原样输出内联侧栏 DialogSidebar（桌面 DOM 与视觉零变化）。
// ≤767px（ui/useMediaQuery.js::NARROW_SCREEN_QUERY）：
//   单行沉浸式顶栏（高度 ≤52px）：
//     左「☰ 会话 N」（打开左侧 Drawer：顶部「切换页面」折叠区 + DialogSidebar）；
//     中「当前节点 · 模式/模型」可点击胶囊（点开底部快捷设置 Bottom Sheet）；
//     右「＋ 新建」（显式新建对话）。
//   宽度实时跨 768/767px 切换时自动关闭所有抽屉并无缝互换外壳。
import { useEffect, useState } from 'react';
import { Button, Drawer } from 'antd';
import { DownOutlined, MenuOutlined, PlusOutlined } from '@ant-design/icons';
import { DialogSidebar } from '../chatSidebar.jsx';
import { MobileDrawerPlatformNav } from '../shell/shellNavContext.jsx';
import { EditButton } from '../ui/permissions.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import './chatMobileChrome.css';

export function ChatSidebar({
  onActiveChange,
  onNewDialog,
  openDrawerSignal = 0,
  runningIds,
  dialogs,
  mobileTopSummary = '',
  mobileBusy = false,
  mobileCtxWarn = false,
  renderQuickSettings,
  ...rest
}) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const [open, setOpen] = useState(false);
  const [quickOpen, setQuickOpen] = useState(false);

  // Back on a desktop width drawers must not linger: the next narrow pass starts closed.
  useEffect(() => {
    if (!narrow) {
      setOpen(false);
      setQuickOpen(false);
    }
  }, [narrow]);

  // External request to open the node/session drawer (e.g. offline node switch CTA).
  useEffect(() => {
    if (narrow && openDrawerSignal > 0) {
      setQuickOpen(false);
      setOpen(true);
    }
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
    setQuickOpen(false);
    onNewDialog?.();
  };
  const pillLabel = mobileTopSummary || '选择节点与模式';

  return (
    <div className="oc-chat-sidebar-mobile oc-chat-mobile-topbar">
      <Button
        className={`oc-chat-sidebar-trigger${runningIds && runningIds.size > 0 ? ' oc-chat-sidebar-trigger--running' : ''}`}
        icon={<MenuOutlined aria-hidden="true" />}
        onClick={() => setOpen(true)}
      >
        会话 {count}
        {runningIds && runningIds.size > 0 ? <span className="oc-dialog-running-dot" aria-hidden="true" /> : null}
      </Button>

      <button
        type="button"
        className={`oc-chat-mobile-pill${mobileCtxWarn ? ' oc-chat-mobile-pill--warn' : ''}`}
        aria-label="会话快捷设置"
        title={pillLabel}
        onClick={() => setQuickOpen(true)}
      >
        {mobileBusy ? <span className="oc-dialog-running-dot" aria-hidden="true" /> : null}
        <span className="oc-chat-mobile-pill-text">{pillLabel}</span>
        <DownOutlined className="oc-chat-mobile-pill-caret" aria-hidden="true" />
      </button>

      <EditButton
        type="primary"
        aria-label="新建对话"
        className="oc-chat-new-btn oc-chat-new-btn-mobile"
        icon={<PlusOutlined aria-hidden="true" />}
        disabled={!onNewDialog || !rest.nodeSel}
        onClick={startNew}
      >
        新建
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
          <MobileDrawerPlatformNav onClose={() => setOpen(false)} />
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

      <Drawer
        rootClassName="oc-chat-bottom-sheet oc-chat-quick-settings"
        placement="bottom"
        size="auto"
        title="会话快捷设置"
        open={quickOpen}
        onClose={() => setQuickOpen(false)}
        destroyOnHidden
      >
        <div className="oc-chat-quick-settings-body">
          {renderQuickSettings ? renderQuickSettings(() => setQuickOpen(false)) : null}
        </div>
      </Drawer>
    </div>
  );
}

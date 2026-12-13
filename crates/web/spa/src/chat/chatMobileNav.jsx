// chat/chatMobileNav.jsx — 会话页侧栏与移动端沉浸式单行顶栏外壳（纯函数组件，无 class）。
//
// ≥768px：输出内联侧栏 DialogSidebar。
// ≤767px（ui/useMediaQuery.js::NARROW_SCREEN_QUERY）：
//   单行沉浸式顶栏（高度 ≤52px）：
//     左「☰ 会话 N」（打开左侧 Drawer：顶部「切换页面」折叠区 + DialogSidebar）；
//     右「当前节点 · 模式/模型」可点击胶囊（点开底部快捷设置 Bottom Sheet）。
//   去掉显式「+ 新建」按钮：在空白态直接提交任务即可自然新建，历史会话内可通过抽屉图标或 /new 回到新任务。
import { useEffect, useState } from 'react';
import { Button, Drawer } from 'antd';
import { DownOutlined, MenuOutlined } from '@ant-design/icons';
import { DialogSidebar } from '../chatSidebar.jsx';
import { MobileDrawerPlatformNav } from '../shell/shellNavContext.jsx';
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

  useEffect(() => {
    if (!narrow) {
      setOpen(false);
      setQuickOpen(false);
    }
  }, [narrow]);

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

// chat/chatMobileNav.jsx — 会话任务侧栏与移动端沉浸式单行顶栏外壳（纯函数组件，无 class）。
//
// ≥768px：常规态与全屏态均保留任务侧栏 DialogSidebar，支持点击顶部按钮随时收起/展开。
// ≤767px：常规态与全屏态均保留左侧「☰ 会话 N」抽屉入口；全屏态下抽屉内隐藏外层平台页面切换，聚焦任务列表。
import { useEffect, useState } from 'react';
import { Button, Drawer } from 'antd';
import { DownOutlined, FullscreenExitOutlined, FullscreenOutlined, MenuOutlined } from '@ant-design/icons';
import { DialogSidebar } from '../chatSidebar.jsx';
import { MobileDrawerPlatformNav } from '../shell/shellNavContext.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import './chatMobileChrome.css';

export function ChatSidebar({
  onActiveChange,
  onNewDialog,
  openDrawerSignal = 0,
  openQuickSettingsSignal = 0,
  runningIds,
  dialogs,
  mobileTopSummary = '',
  mobileBusy = false,
  mobileCtxWarn = false,
  fullscreen = false,
  sidebarCollapsed = false,
  onToggleSidebar,
  onToggleFullscreen,
  renderOperatorSelect,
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

  useEffect(() => {
    if (narrow && openQuickSettingsSignal > 0) {
      setOpen(false);
      setQuickOpen(true);
    }
  }, [narrow, openQuickSettingsSignal]);

  if (!narrow) {
    if (sidebarCollapsed) return null;
    return (
      <DialogSidebar
        dialogs={dialogs}
        runningIds={runningIds}
        onActiveChange={onActiveChange}
        onNewDialog={onNewDialog}
        onCollapse={onToggleSidebar}
        fullscreen={fullscreen}
        onToggleFullscreen={onToggleFullscreen}
        renderOperatorSelect={renderOperatorSelect}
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
    <div className={`oc-chat-sidebar-mobile oc-chat-mobile-topbar${fullscreen ? ' oc-chat-mobile-topbar--fullscreen' : ''}`}>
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

      {onToggleFullscreen ? (
        <Button
          className={`oc-chat-mobile-fs-btn${fullscreen ? ' oc-chat-mobile-fs-btn--active' : ''}`}
          aria-label={fullscreen ? '退出全屏' : '全屏显示'}
          aria-pressed={fullscreen}
          icon={fullscreen ? <FullscreenExitOutlined aria-hidden="true" /> : <FullscreenOutlined aria-hidden="true" />}
          onClick={onToggleFullscreen}
        />
      ) : null}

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
          {!fullscreen ? <MobileDrawerPlatformNav onClose={() => setOpen(false)} /> : null}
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
        title="Operator 与模式设置"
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

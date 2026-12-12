// ui/responsiveSheet.jsx — 桌面 Modal / 移动端 Bottom Sheet 或全屏 Drawer 薄封装（纯函数，无 class）。
//
// ≥768px：原样渲染 antd Modal（保持既有桌面布局、焦点与测试契约零变化）。
// ≤767px（NARROW_SCREEN_QUERY）：
//   - variant="bottom"（默认）：底部弹出圆角 Drawer（max-height 85dvh + 底部安全区留白）；
//   - variant="fullscreen"：全屏底部 Drawer（高 var(--oc-vvh, 100dvh)，供长转录与子会话阅读）。
import { Drawer, Modal } from 'antd';
import { NARROW_SCREEN_QUERY, useMediaQuery } from './useMediaQuery.js';

export function ResponsiveSheet({
  open,
  title,
  onClose,
  footer,
  children,
  variant = 'bottom',
  width,
  closable = true,
  maskClosable = true,
  keyboard = true,
  destroyOnHidden = true,
  rootClassName,
  extra,
  bodyStyle,
}) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  if (!narrow) {
    return (
      <Modal
        open={open}
        title={title}
        onCancel={closable ? onClose : undefined}
        footer={footer}
        width={width}
        closable={closable}
        mask={{ closable: maskClosable }}
        keyboard={keyboard}
        destroyOnHidden={destroyOnHidden}
        rootClassName={rootClassName}
      >
        {children}
      </Modal>
    );
  }

  const isFullscreen = variant === 'fullscreen';
  const sheetClass = [
    isFullscreen ? 'oc-chat-fullscreen-sheet' : 'oc-chat-bottom-sheet',
    rootClassName,
  ].filter(Boolean).join(' ');

  return (
    <Drawer
      open={open}
      title={title}
      placement="bottom"
      size={isFullscreen ? '100dvh' : 'auto'}
      onClose={closable ? onClose : undefined}
      closable={closable}
      mask={{ closable: maskClosable }}
      keyboard={keyboard}
      destroyOnHidden={destroyOnHidden}
      footer={footer === null ? null : footer}
      extra={extra}
      rootClassName={sheetClass}
      styles={{
        wrapper: isFullscreen
          ? { height: 'var(--oc-vvh, 100dvh)', maxHeight: 'var(--oc-vvh, 100dvh)' }
          : { maxHeight: '85dvh' },
        body: bodyStyle,
      }}
    >
      {children}
    </Drawer>
  );
}

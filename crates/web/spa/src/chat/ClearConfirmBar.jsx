import { Alert, Button, Space, Typography } from 'antd';
import { EditButton } from '../ui/permissions.jsx';
import { clearBannerText } from './sessionGates.js';

// Countdown bar for the armed clear-context guard (TUI clear_confirm.rs
// banner + status chip, rendered as one Alert between the queue fold and the
// composer). aria-label="clear-confirm" is the DOM contract the tests and
// acceptance script pin. Enter / Esc stay live on the composer itself — the
// bar's buttons are the pointer equivalents.
export function ClearConfirmBar({ remaining, onConfirm, onCancel }) {
  const { Text } = Typography;
  return (
    <Alert
      className="oc-clear-confirm-bar"
      role="status"
      aria-label="clear-confirm"
      type="warning"
      showIcon
      style={{ marginTop: 12 }}
      title={(
        <Space size={8} wrap>
          <span>{clearBannerText(remaining)}</span>
          <Text type="secondary" style={{ fontSize: 12 }}>Enter / Shift+Tab 立即执行 · Esc 取消</Text>
        </Space>
      )}
      action={(
        <Space size={4}>
          <EditButton size="small" type="primary" onClick={onConfirm}>确认</EditButton>
          <Button size="small" onClick={onCancel}>取消</Button>
        </Space>
      )}
    />
  );
}

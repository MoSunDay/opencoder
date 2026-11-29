// Header switch between the light and dark theme modes. Stateless: the shell
// owns the mode (shell/themeMode.js useThemeModeController) and passes it
// down with its setter; the button only names and triggers the switch.
import { MoonOutlined, SunOutlined } from '@ant-design/icons';
import { Button, Tooltip } from 'antd';
import { normalizeThemeMode } from './themeMode.js';

/// Accessible name of the switch: the mode a click would move to.
export const themeToggleLabel = (mode) => (normalizeThemeMode(mode) === 'dark' ? '切换到浅色主题' : '切换到深色主题');

export function ThemeToggle({ mode, onChange }) {
  const current = normalizeThemeMode(mode);
  const label = themeToggleLabel(current);
  return (
    <Tooltip title={label}>
      <Button
        className="fleet-theme-toggle"
        size="small"
        type="text"
        aria-label={label}
        aria-pressed={current === 'dark'}
        icon={current === 'dark' ? <SunOutlined /> : <MoonOutlined />}
        onClick={() => onChange?.(current === 'dark' ? 'light' : 'dark')}
      />
    </Tooltip>
  );
}

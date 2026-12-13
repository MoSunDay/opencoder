// chat/CommandMenuPopover.jsx — 桌面端 Composer 上方 / $ @ # 命令补全浮层（支持 TUI 键盘高亮与导航，纯函数无 class）。
import { useEffect, useRef } from 'react';
import { Typography } from 'antd';
import { MONO_VAR } from '../ui/mono.js';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';

const { Text } = Typography;

export function CommandMenuPopover({ entries = [], activeIndex = 0, onHoverIndex, onPick }) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const activeRef = useRef(null);

  useEffect(() => {
    if (activeRef.current && typeof activeRef.current.scrollIntoView === 'function') {
      activeRef.current.scrollIntoView({ block: 'nearest' });
    }
  }, [activeIndex, entries.length]);

  if (narrow || !Array.isArray(entries) || entries.length === 0) return null;
  return (
    <div className="oc-chat-command-menu" role="listbox" aria-label="命令补全">
      <div className="oc-chat-command-menu-list">
        {entries.map((entry, idx) => {
          const active = idx === activeIndex;
          return (
            <div
              key={entry.cmd}
              ref={active ? activeRef : null}
              role="option"
              aria-selected={active}
              className={`oc-chat-command-row${active ? ' oc-chat-command-row--active' : ''}`}
              data-cmd={entry.cmd}
              onMouseEnter={() => onHoverIndex?.(idx)}
              onMouseDown={(e) => {
                // Keep textarea focus so user stays in composer after pick.
                e.preventDefault();
              }}
              onClick={() => onPick?.(entry)}
            >
              <Text strong className="oc-chat-command-cmd" style={{ fontFamily: MONO_VAR }}>{entry.cmd}</Text>
              <Text type="secondary" className="oc-chat-command-desc">{entry.desc}</Text>
            </div>
          );
        })}
      </div>
      <div className="oc-chat-command-menu-footer" aria-hidden="true">
        <span>↑↓ 选择</span>
        <span>Enter / Tab 确认</span>
        <span>Esc 关闭</span>
      </div>
    </div>
  );
}

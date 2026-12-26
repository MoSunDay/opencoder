// chat/MobileInlineCommandStrip.jsx — 移动端键入 / $ @ # 时的非抢焦行内触屏补全条（纯函数组件，无 class）。
import { CloseOutlined, UnorderedListOutlined } from '@ant-design/icons';
import { Button, Typography } from 'antd';
import { MONO_VAR } from '../ui/mono.js';

const { Text } = Typography;

const MAX_INLINE_ITEMS = 8;

export function MobileInlineCommandStrip({
  entries = [],
  onPick,
  onExpandSheet,
  onDismiss,
}) {
  if (!Array.isArray(entries) || entries.length === 0) return null;
  const visible = entries.slice(0, MAX_INLINE_ITEMS);
  const keepFocus = (event) => {
    event.preventDefault();
  };

  return (
    <div
      className="oc-mobile-inline-cmd-strip"
      role="listbox"
      aria-label="移动端命令补全"
    >
      <div className="oc-mobile-inline-cmd-scroll">
        {visible.map((entry) => (
          <button
            key={entry.cmd}
            type="button"
            role="option"
            aria-selected={false}
            className="oc-mobile-inline-cmd-pill"
            data-cmd={entry.cmd}
            onMouseDown={keepFocus}
            onClick={() => onPick?.(entry)}
          >
            <Text strong className="oc-mobile-inline-cmd-label" style={{ fontFamily: MONO_VAR }}>
              {entry.cmd}
            </Text>
            {entry.desc ? (
              <span className="oc-mobile-inline-cmd-desc">{entry.desc}</span>
            ) : null}
          </button>
        ))}
      </div>
      <div className="oc-mobile-inline-cmd-actions">
        {onExpandSheet ? (
          <Button
            size="small"
            type="text"
            className="oc-mobile-inline-cmd-btn"
            aria-label="展开全部命令面板"
            icon={<UnorderedListOutlined aria-hidden="true" />}
            onMouseDown={keepFocus}
            onClick={onExpandSheet}
          />
        ) : null}
        {onDismiss ? (
          <Button
            size="small"
            type="text"
            className="oc-mobile-inline-cmd-btn"
            aria-label="关闭命令补全"
            icon={<CloseOutlined aria-hidden="true" />}
            onMouseDown={keepFocus}
            onClick={onDismiss}
          />
        ) : null}
      </div>
    </div>
  );
}

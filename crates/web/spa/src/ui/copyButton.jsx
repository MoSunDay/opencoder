// ui/copyButton.jsx — 轻量一键复制按钮（带「已复制」即时状态反馈，纯函数无 class）。
import { useEffect, useRef, useState } from 'react';
import { CheckOutlined, CopyOutlined } from '@ant-design/icons';
import { copyText } from './clipboard.js';

export function CopyButton({
  text,
  label = '复制',
  copiedLabel = '已复制',
  ariaLabel = '复制内容',
  className = '',
}) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef(null);

  useEffect(() => () => {
    if (timerRef.current) clearTimeout(timerRef.current);
  }, []);

  const handleClick = async (e) => {
    e.stopPropagation();
    const ok = await copyText(text);
    if (!ok) return;
    setCopied(true);
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      setCopied(false);
    }, 1800);
  };

  return (
    <button
      type="button"
      className={['oc-copy-btn', copied ? 'oc-copy-btn--copied' : '', className].filter(Boolean).join(' ')}
      aria-label={ariaLabel}
      onClick={handleClick}
    >
      {copied ? <CheckOutlined aria-hidden="true" /> : <CopyOutlined aria-hidden="true" />}
      <span>{copied ? copiedLabel : label}</span>
    </button>
  );
}

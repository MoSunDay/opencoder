// ui/tuiSpinner.jsx — 10-frame Braille spinner matching crates/tui/src/chat_types.rs::SPINNER (纯函数无 class).
import { useEffect, useState } from 'react';

export const TUI_SPINNER_FRAMES = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

export function TuiSpinner({ active = true, className = 'oc-tui-spinner' }) {
  const [idx, setIdx] = useState(0);
  useEffect(() => {
    if (!active) {
      setIdx(0);
      return undefined;
    }
    const id = setInterval(() => {
      setIdx((n) => (n + 1) % TUI_SPINNER_FRAMES.length);
    }, 100);
    return () => clearInterval(id);
  }, [active]);
  return (
    <span className={className} aria-hidden="true">
      {TUI_SPINNER_FRAMES[idx]}
    </span>
  );
}

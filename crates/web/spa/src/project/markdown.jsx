// markdown.jsx — project-module markdown renderer (project/initiative detail,
// plan_md, run snapshots, assistant transcript messages). This is the SPA's ONLY
// dangerouslySetInnerHTML sink: marked GFM output is sanitized through DOMPurify
// before rendering (defense in depth), so even if user- or LLM-authored content
// carries hostile HTML (script/onevent/javascript: URLs), it never reaches the DOM.
//
// Post-render DOM enhancement wraps wide tables in horizontal scroll containers
// and attaches a lightweight language + copy button header to fenced code blocks
// (using LAN-safe clipboard fallback).

import { memo, useEffect, useMemo, useRef } from 'react';
import { marked } from 'marked';
import DOMPurify from 'dompurify';
import { copyText } from '../ui/clipboard.js';
import './project.css';

function extractCodeLang(pre) {
  const code = pre.querySelector('code');
  const cls = code ? String(code.className || '') : '';
  const m = cls.match(/language-([A-Za-z0-9_+-]+)/);
  return m ? m[1] : '';
}

/// <Markdown text={md}/> — empty/absent text renders an em-dash placeholder
/// (the panel convention for "nothing here yet"), anything else renders GFM.
export const Markdown = memo(function Markdown({ text }) {
  const containerRef = useRef(null);
  const html = useMemo(() => {
    try { return DOMPurify.sanitize(marked.parse(String(text || ''), { gfm: true, breaks: true, async: false })); }
    catch { return null; }
  }, [text]);

  useEffect(() => {
    const root = containerRef.current;
    if (!root || html === null) return undefined;
    const cleanups = [];

    // Wrap tables so wide multi-column GFM tables scroll internally on 375px screens.
    root.querySelectorAll('table').forEach((table) => {
      if (table.parentElement?.classList.contains('oc-md-table-wrap')) return;
      const wrap = document.createElement('div');
      wrap.className = 'oc-md-table-wrap';
      table.parentNode?.insertBefore(wrap, table);
      wrap.appendChild(table);
    });

    // Attach lightweight code-block header with language label + 1-click copy button.
    root.querySelectorAll('pre').forEach((pre) => {
      if (pre.parentElement?.classList.contains('oc-md-code-block')) return;
      const codeText = pre.querySelector('code')?.textContent ?? pre.textContent ?? '';
      const lang = extractCodeLang(pre);

      const box = document.createElement('div');
      box.className = 'oc-md-code-block';

      const bar = document.createElement('div');
      bar.className = 'oc-md-code-header';

      const langEl = document.createElement('span');
      langEl.className = 'oc-md-code-lang';
      langEl.textContent = lang || 'code';

      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'oc-copy-btn oc-md-copy-btn';
      btn.setAttribute('aria-label', '复制代码');
      btn.textContent = '复制';

      let timer = null;
      const onClick = async (e) => {
        e.stopPropagation();
        const ok = await copyText(codeText);
        if (!ok) return;
        btn.textContent = '已复制';
        btn.classList.add('oc-copy-btn--copied');
        if (timer) clearTimeout(timer);
        timer = setTimeout(() => {
          timer = null;
          btn.textContent = '复制';
          btn.classList.remove('oc-copy-btn--copied');
        }, 1800);
      };
      btn.addEventListener('click', onClick);
      cleanups.push(() => {
        btn.removeEventListener('click', onClick);
        if (timer) clearTimeout(timer);
      });

      bar.appendChild(langEl);
      bar.appendChild(btn);
      pre.parentNode?.insertBefore(box, pre);
      box.appendChild(bar);
      box.appendChild(pre);
    });

    return () => {
      cleanups.forEach((fn) => fn());
    };
  }, [html]);

  if (!text) {
    return <div className="md-body md-body--empty">—</div>;
  }
  if (html === null) return <div className="md-body" style={{ whiteSpace: 'pre-wrap' }}>{String(text)}</div>;
  return <div ref={containerRef} className="md-body" dangerouslySetInnerHTML={{ __html: html }} />;
});

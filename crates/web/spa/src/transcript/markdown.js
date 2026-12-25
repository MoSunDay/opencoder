// Markdown → styled logical lines, matching tui/src/markdown.rs. Keeping
// preview and body in one representation avoids stripping a raw Markdown
// line (which corrupts fences, lists and multiline inline formatting).
import { marked } from 'marked';
import { sayBodyParts, sayPreview } from '../sayText.js';

const RULE = '─'.repeat(19);
const MARKDOWN_CACHE_MAX = 256;
const MARKDOWN_CACHE_MAX_LEN = 64 * 1024;
const markdownCache = new Map();

const NAMED_ENTITIES = Object.freeze({
  amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: '\u00a0',
  copy: '©', reg: '®', trade: '™', mdash: '—', ndash: '–', hellip: '…',
  lsquo: '‘', rsquo: '’', ldquo: '“', rdquo: '”', laquo: '«', raquo: '»',
  bull: '•', middot: '·', times: '×', divide: '÷', plusmn: '±', deg: '°',
  sect: '§', para: '¶', euro: '€', pound: '£', yen: '¥', cent: '¢',
  larr: '←', rarr: '→', uarr: '↑', darr: '↓', harr: '↔',
  le: '≤', ge: '≥', ne: '≠', asymp: '≈', equiv: '≡', infin: '∞', minus: '−',
  check: '✓', cross: '✗', star: '☆', ensp: '\u2002', emsp: '\u2003',
  thinsp: '\u2009', zwj: '\u200d', zwnj: '\u200c', shy: '\u00ad',
  vert: '|', sol: '/', bsol: '\\', colon: ':', semi: ';', comma: ',',
  period: '.', excl: '!', quest: '?', num: '#', dollar: '$', percnt: '%',
  lpar: '(', rpar: ')', lsqb: '[', rsqb: ']', lcub: '{', rcub: '}',
  ast: '*', lowbar: '_', grave: '`', hat: '^', tilde: '~',
});

const WIN1252_C1 = Object.freeze({
  0x80: 0x20ac, 0x82: 0x201a, 0x83: 0x0192, 0x84: 0x201e, 0x85: 0x2026,
  0x86: 0x2020, 0x87: 0x2021, 0x88: 0x02c6, 0x89: 0x2030, 0x8a: 0x0160,
  0x8b: 0x2039, 0x8c: 0x0152, 0x8e: 0x017d, 0x91: 0x2018, 0x92: 0x2019,
  0x93: 0x201c, 0x94: 0x201d, 0x95: 0x2022, 0x96: 0x2013, 0x97: 0x2014,
  0x98: 0x02dc, 0x99: 0x2122, 0x9a: 0x0161, 0x9b: 0x203a, 0x9c: 0x0153,
  0x9e: 0x017e, 0x9f: 0x0178,
});

const ENTITY_RE = /&(?:#[xX]([0-9a-fA-F]+)|#([0-9]+)|([a-zA-Z][a-zA-Z0-9]+));/g;

const span = (text, style = {}) => ({ text, ...style });
export const rowText = (row) => row.map((part) => part.text).join('');

function decodeCodePoint(code) {
  if (!Number.isFinite(code) || code === 0 || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) {
    return '\ufffd';
  }
  const mapped = WIN1252_C1[code] || code;
  return String.fromCodePoint(mapped);
}

// Pure zero-DOM HTML entity decoder: never touches `document` or parses HTML.
export function decodeHtmlEntities(text) {
  const str = String(text ?? '');
  if (str.indexOf('&') === -1) return str;
  return str.replace(ENTITY_RE, (match, hex, dec, name) => {
    if (hex !== undefined) return decodeCodePoint(parseInt(hex, 16));
    if (dec !== undefined) return decodeCodePoint(parseInt(dec, 10));
    const named = NAMED_ENTITIES[name] ?? NAMED_ENTITIES[name.toLowerCase()];
    return named !== undefined ? named : match;
  });
}

function inline(tokens, style = {}) {
  return (tokens || []).flatMap((token) => {
    switch (token.type) {
      case 'strong': return inline(token.tokens, { ...style, bold: true });
      case 'em': return inline(token.tokens, { ...style, italic: true });
      case 'del': return inline(token.tokens, { ...style, strike: true });
      case 'codespan': return [span('`' + decodeHtmlEntities(token.text) + '`', { ...style, code: true })];
      case 'link': return [span('[', style), ...inline(token.tokens, { ...style, link: true }), span(']', style)];
      case 'image': return [span(decodeHtmlEntities(token.text || ''), style)];
      case 'br': return [span('\n', style)];
      case 'html': return [];
      default: return token.tokens ? inline(token.tokens, style) : [span(decodeHtmlEntities(token.text || ''), style)];
    }
  });
}

function lines(spans) {
  const rows = [[]];
  for (const part of spans) {
    part.text.split('\n').forEach((text, i) => {
      if (i) rows.push([]);
      if (text) rows[rows.length - 1].push({ ...part, text });
    });
  }
  return rows;
}

function blocks(tokens, depth = 0, style = {}) {
  return (tokens || []).flatMap((token) => {
    switch (token.type) {
      case 'heading': return [...lines(inline(token.tokens, { ...style, heading: token.depth, bold: true })), []];
      case 'paragraph': return [...lines(inline(token.tokens, style)), []];
      case 'text': return lines(inline(token.tokens || [token], style));
      case 'space': case 'def': case 'html': return [];
      case 'hr': return [[span(RULE, { muted: true })]];
      case 'code': {
        const code = token.text.replace(/\n$/, '').split('\n');
        return [
          [span('┌ ' + (token.lang || '') + ' ', { muted: true })],
          ...code.map((text) => [span(text ? '│ ' : '│', { muted: true }), span(text, { code: true })]),
          [span('└' + RULE, { muted: true })], [],
        ];
      }
      case 'blockquote': {
        const rows = blocks(token.tokens, depth, { ...style, muted: true });
        if (rows.length) rows[0] = [span('▎ ', { muted: true }), ...rows[0]];
        return rows;
      }
      case 'list': return token.items.flatMap((item, index) => {
        const rows = blocks(item.tokens, depth + 1, style);
        const prefix = '  '.repeat(depth) + (token.ordered ? `${index + 1}. ` : '• ');
        if (!rows.length) rows.push([]);
        rows[0] = [span(prefix, style), ...rows[0]];
        return rows;
      });
      case 'table': {
        // TUI's table events retain all cell text in row order. On the Web
        // use explicit column separators so columns remain distinguishable.
        const tableRow = (cells) => cells.flatMap((cell, i) => [
          ...(i ? [span(' │ ', { muted: true })] : []), ...inline(cell.tokens, style),
        ]);
        return [tableRow(token.header), ...token.rows.map(tableRow), []];
      }
      default: return token.tokens ? blocks(token.tokens, depth, style) : [];
    }
  });
}

export function markdownRowsUncached(text) {
  const rows = blocks(marked.lexer(String(text || ''), { gfm: true }));
  while (rows.length && !rowText(rows[rows.length - 1]).trim()) rows.pop();
  return rows;
}

export function clearMarkdownCache() {
  markdownCache.clear();
}

export function markdownCacheSize() {
  return markdownCache.size;
}

export function markdownRows(text) {
  const src = String(text || '');
  if (!src) return [];
  if (src.length <= MARKDOWN_CACHE_MAX_LEN) {
    const cached = markdownCache.get(src);
    if (cached !== undefined) {
      markdownCache.delete(src);
      markdownCache.set(src, cached);
      return cached;
    }
  }
  const rows = markdownRowsUncached(src);
  if (src.length <= MARKDOWN_CACHE_MAX_LEN) {
    if (markdownCache.size >= MARKDOWN_CACHE_MAX) {
      markdownCache.delete(markdownCache.keys().next().value);
    }
    markdownCache.set(src, rows);
  }
  return rows;
}

export function textRows(text, streaming = false) {
  const plain = () => String(text || '').split('\n').map((line) => [span(line)]);
  if (streaming) return plain();
  try { return markdownRows(text); }
  catch { return plain(); }
}

export function sayPresentation(parts, streaming = false) {
  const say = Array.isArray(parts) ? parts : [];
  const isText = (part) => part?.kind === 'text' && typeof part.text === 'string' && !part.image;
  if (streaming) {
    const preview = sayPreview(say);
    const body = sayBodyParts(say, preview);
    const rows = textRows(body.filter(isText).map((part) => part.text).join(''), true);
    while (rows.length && !rowText(rows[0]).trim()) rows.shift();
    return { preview, rows, other: body.filter((part) => !isText(part)) };
  }
  const rows = textRows(say.filter(isText).map((part) => part.text).join(''), streaming);
  const first = rows.findIndex((row) => rowText(row).trim());
  const body = first < 0 ? [] : rows.slice(first + 1);
  return {
    preview: first < 0 ? '' : rowText(rows[first]).trim(),
    rows: body.some((row) => rowText(row).trim()) ? body : [],
    other: say.filter((part) => !isText(part)),
  };
}

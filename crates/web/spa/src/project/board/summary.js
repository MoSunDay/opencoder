import { marked } from 'marked';

const SUMMARY_CACHE_MAX = 512;
const SUMMARY_CACHE_MAX_LEN = 64 * 1024;
const summaryCache = new Map();

// Rejects any character or line-start construct that `marked.lexer` could
// interpret as Markdown or HTML so plain cards skip lexing completely.
const MARKDOWN_INLINE_RE = /[#*_`~\[\]<>\\|&]/;
const MARKDOWN_BLOCK_RE = /(?:^|\n)[ \t]*(?:[-+*=]|\d+[.)]| {4}|\t)/;

function readable(tokens, separator = ' ') {
  return tokens.map((token) => {
    if (token.type === 'html') return '';
    if (token.items) return token.items.map((item) => readable(item.tokens || [])).join(' ');
    if (token.header) return [...token.header, ...token.rows.flat()].map((cell) => readable(cell.tokens || [])).join(' ');
    if (token.tokens) return readable(token.tokens, '');
    return token.text || '';
  }).join(separator);
}

function truncateSummary(text) {
  const clean = text.replace(/\s+/g, ' ').trim();
  return clean.length > 240 ? `${clean.slice(0, 240)}…` : clean;
}

export function isPlainSummaryText(raw) {
  return !MARKDOWN_INLINE_RE.test(raw) && !MARKDOWN_BLOCK_RE.test(raw);
}

export function taskSummaryUncached(markdown) {
  if (!markdown) return '';
  return truncateSummary(readable(marked.lexer(String(markdown))));
}

export function clearTaskSummaryCache() {
  summaryCache.clear();
}

export function taskSummaryCacheSize() {
  return summaryCache.size;
}

export function taskSummary(markdown) {
  if (!markdown) return '';
  const raw = String(markdown);
  if (raw.length <= SUMMARY_CACHE_MAX_LEN) {
    const cached = summaryCache.get(raw);
    if (cached !== undefined) {
      summaryCache.delete(raw);
      summaryCache.set(raw, cached);
      return cached;
    }
  }
  const result = isPlainSummaryText(raw)
    ? truncateSummary(raw)
    : truncateSummary(readable(marked.lexer(raw)));
  if (raw.length <= SUMMARY_CACHE_MAX_LEN) {
    if (summaryCache.size >= SUMMARY_CACHE_MAX) {
      summaryCache.delete(summaryCache.keys().next().value);
    }
    summaryCache.set(raw, result);
  }
  return result;
}

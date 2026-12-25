// Pure-functional JSON syntax error locator (zero CodeMirror / Lezer dependency,
// keeping workspace/tree/todoEditor bundles free of the 320+ KB editor stack).
function findJsonErrorOffset(text) {
  const n = text.length;
  let i = 0;
  const skipWs = () => {
    while (i < n) {
      const c = text.charCodeAt(i);
      if (c === 32 || c === 9 || c === 10 || c === 13) i += 1;
      else break;
    }
  };
  const parseString = () => {
    if (text[i] !== '"') return false;
    i += 1;
    while (i < n) {
      const ch = text.charCodeAt(i);
      if (ch === 34) { i += 1; return true; }
      if (ch < 32) return false;
      if (ch === 92) {
        i += 1;
        if (i >= n) return false;
        const esc = text[i];
        if (esc === 'u') {
          if (!/^[0-9a-fA-F]{4}$/.test(text.slice(i + 1, i + 5))) return false;
          i += 5;
        } else if ('"\\/bfnrt'.includes(esc)) {
          i += 1;
        } else {
          return false;
        }
      } else {
        i += 1;
      }
    }
    return false;
  };
  const parseNumber = () => {
    const rest = text.slice(i);
    const m = /^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(rest);
    if (!m) return false;
    i += m[0].length;
    return true;
  };
  const parseValue = () => {
    skipWs();
    if (i >= n) return false;
    const ch = text[i];
    if (ch === '"') return parseString();
    if (ch === '{') {
      i += 1; skipWs();
      if (text[i] === '}') { i += 1; return true; }
      while (i < n) {
        skipWs();
        if (!parseString()) return false;
        skipWs();
        if (text[i] !== ':') return false;
        i += 1;
        if (!parseValue()) return false;
        skipWs();
        if (text[i] === ',') { i += 1; continue; }
        if (text[i] === '}') { i += 1; return true; }
        return false;
      }
      return false;
    }
    if (ch === '[') {
      i += 1; skipWs();
      if (text[i] === ']') { i += 1; return true; }
      while (i < n) {
        if (!parseValue()) return false;
        skipWs();
        if (text[i] === ',') { i += 1; continue; }
        if (text[i] === ']') { i += 1; return true; }
        return false;
      }
      return false;
    }
    if (text.startsWith('true', i)) { i += 4; return true; }
    if (text.startsWith('false', i)) { i += 5; return true; }
    if (text.startsWith('null', i)) { i += 4; return true; }
    if (ch === '-' || (ch >= '0' && ch <= '9')) return parseNumber();
    return false;
  };
  if (!parseValue()) return i;
  skipWs();
  return i < n ? i : n;
}

export function jsonLocation(text) {
  const offset = findJsonErrorOffset(text);
  const prefix = text.slice(0, offset);
  return { line: prefix.split('\n').length, column: prefix.length - prefix.lastIndexOf('\n') };
}

// Preserve numeric lexemes (including integers beyond Number.MAX_SAFE_INTEGER).
export function formatJson(text) {
  JSON.parse(text);
  const tokens = text.match(/"(?:\\.|[^"\\])*"|[{}\[\],:]|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null/g) || [];
  let depth = 0; let out = '';
  const newline = () => { out += '\n' + '  '.repeat(depth); };
  tokens.forEach((token, i) => {
    const previous = tokens[i - 1]; const next = tokens[i + 1];
    if (token === '{' || token === '[') {
      out += token; depth++;
      if (next !== '}' && next !== ']') newline();
    } else if (token === '}' || token === ']') {
      depth--;
      if (previous !== '{' && previous !== '[') newline();
      out += token;
    } else if (token === ',') { out += ','; newline(); }
    else if (token === ':') out += ': ';
    else out += token;
  });
  return out;
}

export function directoryPaths(files, directories = []) {
  return [...new Set([...directories, ...Object.keys(files).flatMap(path =>
    path.split('/').slice(0, -1).map((_, index) => path.split('/').slice(0, index + 1).join('/')))])].sort();
}

export function fileTree(paths, errors = [], changed = [], directories = []) {
  const roots = []; const nodes = new Map();
  const folders = new Set(directoryPaths(Object.fromEntries(paths.map(path => [path, ''])), directories));
  for (const path of [...new Set([...folders, ...paths])].sort()) {
    let parent = roots; let key = '';
    const parts = path.split('/');
    parts.forEach((part, i) => {
      key = key ? `${key}/${part}` : part;
      if (!nodes.has(key)) {
        const leaf = i === parts.length - 1 && !folders.has(key);
        const error = errors.some(e => e.path === key || !leaf && e.path.startsWith(key + '/'));
        const node = { key, title: `${error ? '⚠ ' : ''}${part}${changed.includes(key) ? ' •' : ''}`, isLeaf: leaf, ...(leaf ? {} : { children: [] }) };
        nodes.set(key, node); parent.push(node);
      }
      parent = nodes.get(key).children;
    });
  }
  const sort = entries => {
    entries.sort((a, b) => Number(a.isLeaf) - Number(b.isLeaf) || a.key.localeCompare(b.key));
    entries.forEach(node => { if (node.children) sort(node.children); });
  };
  sort(roots);
  return roots;
}

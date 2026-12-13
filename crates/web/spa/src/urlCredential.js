// urlCredential.js — URL-carried credential capture (login without the modal).
//
// Product contract (LAN convenience): a link like
//   http://host:port/?token=SECRET   (query form)
//   http://host:port/#token=SECRET   (fragment form — fragments never reach
//                                     the server, so no access-log leak;
//                                     preferred for sharing)
//   http://host:port/agent#chat?token=SECRET&node=n1 (route+params fragment)
// logs the visitor in automatically; `base` rides the same two channels for
// SPAs hosted off-origin. Params are adopted once and immediately scrubbed
// from the address bar via history.replaceState — the secret must not linger
// in a copy/paste-able URL. Pure string/URL work only: the unit suite covers
// every case without jsdom.

const CREDENTIAL_KEYS = ['token', 'base'];

/// Parse fragment query parameters while preserving an optional leading
/// subroute token (e.g. `#chat?token=a&node=n1` → prefix `'chat'`, params `token=a&node=n1`).
/// Plain anchor hashes without `=` (e.g. `#chat`, `#fleet`) return null and stay untouched.
function parseHashFragment(hash) {
  if (!hash || !hash.startsWith('#')) {
    return null;
  }
  const body = hash.slice(1);
  if (!body.includes('=')) {
    return null;
  }
  const qIdx = body.indexOf('?');
  if (qIdx > 0 && !body.slice(0, qIdx).includes('=')) {
    return { prefix: body.slice(0, qIdx), sep: '?', params: new URLSearchParams(body.slice(qIdx + 1)) };
  }
  return { prefix: '', sep: '', params: new URLSearchParams(body) };
}

function takePair(params) {
  if (!params) {
    return { token: '', base: '' };
  }
  const token = String(params.get('token') || '').trim();
  const base = String(params.get('base') || '').trim();
  CREDENTIAL_KEYS.forEach((key) => params.delete(key));
  return { token, base };
}

/// urlCredential(href) → { captured, token, base, clean }.
export function urlCredential(href) {
  const url = new URL(href);
  const searchParams = new URLSearchParams(url.searchParams);
  const hashFrag = parseHashFragment(url.hash);
  const fromQuery = takePair(searchParams);
  const fromHash = takePair(hashFrag?.params || null);
  const token = fromQuery.token || fromHash.token;
  const base = fromQuery.base || fromHash.base;
  const captured = Boolean(token || base);
  if (!captured) {
    return { captured: false, token: '', base: '', clean: null };
  }
  const query = searchParams.toString();
  let rebuiltHash = url.hash.slice(1);
  if (hashFrag) {
    const rest = hashFrag.params.toString();
    rebuiltHash = hashFrag.prefix
      ? (rest ? `${hashFrag.prefix}${hashFrag.sep}${rest}` : hashFrag.prefix)
      : rest;
  }
  const hash = rebuiltHash ? '#' + rebuiltHash : '';
  return {
    captured: true,
    token,
    base,
    clean: url.pathname + (query ? '?' + query : '') + hash,
  };
}

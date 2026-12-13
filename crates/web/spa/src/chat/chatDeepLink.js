// chat/chatDeepLink.js — Agent Chat 参数路由（/agent#chat[?node=...&mode=...&new=1]）与安全深链解析（纯函数，无 class）。
//
// 支持格式：
//   1. 规范路由：/agent#chat、/agent#chat?node=<id|name>&mode=operator|agent&new=1&session=<id>
//      以及 /agent#chat&node=... 形式与 /#chat?... 简写；
//   2. 向后兼容：/?page=chat&node=...&mode=...&new=1。
// 严格校验参数白名单，不与既有 #execution= / #project= / ?brain_run= 深链冲突。
import { splitBaseAndCategory } from '../shell/router.js';

const SAFE_ID_RE = /^[A-Za-z0-9._:-]{1,128}$/;
const ALLOWED_MODES = new Set(['operator', 'agent']);

function parseHashChatParams(hash) {
  const raw = String(hash || '').replace(/^#/, '').trim();
  if (!raw) return null;
  const match = /^chat(?:([?&])(.*))?$/i.exec(raw);
  if (!match) return null;
  return new URLSearchParams(match[2] || '');
}

export function parseChatDeepLink(search = '', hash = '', pathname = '') {
  const s = new URLSearchParams(String(search || '').replace(/^\?/, ''));
  const rawHash = String(hash || '').replace(/^#/, '');
  const hRaw = rawHash.includes('=') && !/^chat(?:[?&]|$)/i.test(rawHash)
    ? new URLSearchParams(rawHash)
    : new URLSearchParams();
  // Never override existing execution / project / brain deep links.
  if (s.get('execution') || hRaw.get('execution') || s.get('project') || hRaw.get('project') || s.has('brain_run')) {
    return null;
  }

  const hashChat = parseHashChatParams(hash);
  const legacyPage = s.get('page') === 'chat';
  if (!hashChat && !legacyPage) return null;

  const getParam = (k) => (hashChat?.get(k) ?? s.get(k) ?? '').trim();
  const rawNode = getParam('node');
  const node = rawNode && SAFE_ID_RE.test(rawNode) ? rawNode : null;
  const rawMode = getParam('mode').toLowerCase();
  const mode = ALLOWED_MODES.has(rawMode) ? rawMode : null;
  const rawNew = getParam('new').toLowerCase();
  const isNew = rawNew === '1' || rawNew === 'true';
  const rawSession = getParam('session') || getParam('dialog');
  const session = rawSession && SAFE_ID_RE.test(rawSession) ? rawSession : null;
  const out = { page: 'chat', node, mode, isNew };
  if (session) out.session = session;
  return out;
}

export function buildChatDeepLink({ origin = '', pathname = '/', nodeId = '', modeKind = 'operator', isNew = true, sessionId = '' } = {}) {
  const params = new URLSearchParams();
  const cleanNode = String(nodeId || '').trim();
  if (cleanNode && SAFE_ID_RE.test(cleanNode)) params.set('node', cleanNode);
  const cleanMode = String(modeKind || '').trim().toLowerCase();
  if (ALLOWED_MODES.has(cleanMode)) params.set('mode', cleanMode);
  const cleanSession = String(sessionId || '').trim();
  if (cleanSession && SAFE_ID_RE.test(cleanSession)) params.set('session', cleanSession);
  if (isNew) params.set('new', '1');
  const { basePrefix } = splitBaseAndCategory(pathname || '/');
  const q = params.toString();
  return `${origin}${basePrefix}/agent#chat${q ? `?${q}` : ''}`;
}

export function stripChatDeepLink(href) {
  const url = new URL(href);
  ['page', 'node', 'mode', 'new', 'session', 'dialog'].forEach((k) => url.searchParams.delete(k));
  if (/^#chat(?:[?&]|$)/i.test(url.hash)) {
    url.hash = '';
  }
  return url.pathname + url.search + url.hash;
}

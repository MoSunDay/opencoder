// chat/chatDeepLink.js — Agent Chat 参数路由（/agent#chat[?operator=...&node=...&fullscreen=1&new=1]）与安全深链解析（纯函数，无 class）。
//
// 支持格式：
//   1. 规范路由：/agent#chat、/agent#chat?operator=<id>&fullscreen=1&new=1&session=<id>
//      向下兼容 /agent#chat?node=<id|name>、/agent#chat&operator=... 与 /#chat?... 简写；
//   2. 向后兼容：/?page=chat&operator=... / ?page=chat&node=...&fullscreen=1&new=1（也兼容 focus=1 / full=1）。
// 严格校验参数白名单，不与既有 #execution= / #project= / ?brain_run= 深链冲突。
import { splitBaseAndCategory } from '../shell/router.js';

const SAFE_ID_RE = /^[A-Za-z0-9._:/-]{1,128}$/;
const ALLOWED_MODES = new Set(['operator', 'agent']);

function isTruthyFlag(value) {
  const clean = String(value || '').trim().toLowerCase();
  return clean === '1' || clean === 'true';
}

function parseHashChatParams(hash) {
  const raw = String(hash || '').replace(/^#/, '').trim();
  if (!raw) return null;
  const match = /^chat(?:([?&])(.*))?$/i.exec(raw);
  if (!match) return null;
  return new URLSearchParams(match[2] || '');
}

function isSafeParam(raw) {
  return Boolean(raw) && SAFE_ID_RE.test(raw) && !raw.includes('..');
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
  const rawOperator = getParam('operator');
  const operator = isSafeParam(rawOperator) ? rawOperator : null;
  const rawNode = getParam('node');
  const node = isSafeParam(rawNode) ? rawNode : null;
  const rawMode = getParam('mode').toLowerCase();
  const mode = ALLOWED_MODES.has(rawMode) ? rawMode : null;
  const isNew = isTruthyFlag(getParam('new'));
  const fullscreen = isTruthyFlag(getParam('fullscreen'))
    || isTruthyFlag(getParam('focus'))
    || isTruthyFlag(getParam('full'));
  const rawSession = getParam('session') || getParam('dialog');
  const session = isSafeParam(rawSession) ? rawSession : null;
  const out = { page: 'chat', node, mode, isNew };
  if (operator) out.operator = operator;
  if (session) out.session = session;
  if (fullscreen) out.fullscreen = true;
  return out;
}

export function buildChatDeepLink({
  origin = '',
  pathname = '/',
  operatorId = '',
  nodeId = '',
  modeKind = 'operator',
  isNew = true,
  sessionId = '',
  fullscreen = false,
} = {}) {
  const params = new URLSearchParams();
  const cleanOp = String(operatorId || '').trim();
  if (isSafeParam(cleanOp)) params.set('operator', cleanOp);
  const cleanNode = String(nodeId || '').trim();
  if (!cleanOp && isSafeParam(cleanNode)) params.set('node', cleanNode);
  const cleanMode = String(modeKind || '').trim().toLowerCase();
  if (ALLOWED_MODES.has(cleanMode)) params.set('mode', cleanMode);
  const cleanSession = String(sessionId || '').trim();
  if (isSafeParam(cleanSession)) params.set('session', cleanSession);
  if (isNew) params.set('new', '1');
  if (fullscreen) params.set('fullscreen', '1');
  const { basePrefix } = splitBaseAndCategory(pathname || '/');
  const q = params.toString();
  return `${origin}${basePrefix}/agent#chat${q ? `?${q}` : ''}`;
}

function migrateChatUrl(href) {
  const url = new URL(href || 'http://localhost/agent#chat', 'http://localhost');
  const hashChat = parseHashChatParams(url.hash);
  const params = new URLSearchParams(hashChat ? hashChat.toString() : '');
  for (const key of ['operator', 'node', 'session', 'dialog', 'new', 'fullscreen', 'focus', 'full']) {
    if (url.searchParams.has(key)) {
      if (!params.has(key)) params.set(key, url.searchParams.get(key) || '');
      url.searchParams.delete(key);
    }
  }
  url.searchParams.delete('page');
  url.searchParams.delete('mode');
  params.delete('focus');
  params.delete('full');
  return { url, params };
}

function serializeChatUrl(url, params) {
  const { basePrefix } = splitBaseAndCategory(url.pathname || '/');
  const search = url.searchParams.toString();
  const q = params.toString();
  return `${basePrefix}/agent${search ? `?${search}` : ''}#chat${q ? `?${q}` : ''}`;
}

export function withChatFullscreen(href, enabled) {
  const { url, params } = migrateChatUrl(href);
  if (enabled) params.set('fullscreen', '1');
  else params.delete('fullscreen');
  return serializeChatUrl(url, params);
}

export function withChatOperator(href, operatorId) {
  const { url, params } = migrateChatUrl(href);
  const clean = String(operatorId || '').trim();
  if (isSafeParam(clean)) {
    params.set('operator', clean);
    params.delete('node');
  } else {
    params.delete('operator');
  }
  return serializeChatUrl(url, params);
}

export function stripChatDeepLink(href) {
  const url = new URL(href);
  ['page', 'operator', 'node', 'mode', 'new', 'session', 'dialog', 'fullscreen', 'focus', 'full']
    .forEach((k) => url.searchParams.delete(k));
  if (parseHashChatParams(url.hash)) {
    url.hash = '';
  }
  return url.pathname + url.search + url.hash;
}

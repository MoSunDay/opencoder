// chat/chatDeepLink.js — 移动端「一键提需求」安全 URL 深链解析与构造（纯函数，无 class）。
//
// 支持 `?page=chat&node=<node_id>&mode=operator|agent&new=1`：
// 严格校验参数白名单，不与既有 execution / project / brain_run 深链冲突。

const SAFE_NODE_RE = /^[A-Za-z0-9._:-]{1,128}$/;
const ALLOWED_MODES = new Set(['operator', 'agent']);

export function parseChatDeepLink(search = '', hash = '') {
  const s = new URLSearchParams(String(search || '').replace(/^\?/, ''));
  const h = new URLSearchParams(String(hash || '').replace(/^#/, ''));
  // Never override existing execution / project / brain deep links.
  if (s.get('execution') || h.get('execution') || s.get('project') || h.get('project') || s.has('brain_run')) {
    return null;
  }
  const page = s.get('page');
  if (page !== 'chat') return null;

  const rawNode = (s.get('node') || '').trim();
  const node = rawNode && SAFE_NODE_RE.test(rawNode) ? rawNode : null;
  const rawMode = (s.get('mode') || '').trim().toLowerCase();
  const mode = ALLOWED_MODES.has(rawMode) ? rawMode : null;
  const rawNew = (s.get('new') || '').trim().toLowerCase();
  const isNew = rawNew === '1' || rawNew === 'true';

  return { page: 'chat', node, mode, isNew };
}

export function buildChatDeepLink({ origin = '', pathname = '/', nodeId = '', modeKind = 'operator', isNew = true } = {}) {
  const params = new URLSearchParams();
  params.set('page', 'chat');
  const cleanNode = String(nodeId || '').trim();
  if (cleanNode && SAFE_NODE_RE.test(cleanNode)) params.set('node', cleanNode);
  const cleanMode = String(modeKind || '').trim().toLowerCase();
  if (ALLOWED_MODES.has(cleanMode)) params.set('mode', cleanMode);
  if (isNew) params.set('new', '1');
  const basePath = pathname || '/';
  return `${origin}${basePath}?${params.toString()}`;
}

export function stripChatDeepLink(href) {
  const url = new URL(href);
  ['page', 'node', 'mode', 'new'].forEach((k) => url.searchParams.delete(k));
  return url.pathname + url.search + url.hash;
}

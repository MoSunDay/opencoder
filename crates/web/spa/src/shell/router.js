// shell/router.js — 一级分类路径路由（/project、/agent、/ontology、/admin）与二级页面 # 路由纯函数（无 class）。
//
// 路由契约：
//   - 一级分类使用 History pathname：
//       项目      → /project   （子页：Overview = /project，Tag = /project#tags）
//       Agent     → /agent     （子页：大脑调度 = /agent，Agent Chat = /agent#chat[?node=...&mode=...&new=1]，
//                                全部执行 = /agent#topics，定时任务 = /agent#schedules，
//                                DAG = /agent#dag，TODO = /agent#todos，Team = /agent#team，Agent 配置 = /agent#agents）
//       Ontology  → /ontology  （子页：图谱 = /ontology，实体 = /ontology#entities，实体类型 = /ontology#types，
//                                关系类型 = /ontology#relationships，数据保鲜 = /ontology#freshness）
//       后台管理   → /admin     （子页：节点列表 = /admin，用户权限 = /admin#users）
//   - 兼容反向代理子路径前缀（如 /console/agent#chat 保留 /console 前缀）。
//   - 兼容既有深链：/#project=...、/#execution=...、/?brain_run=...、/?page=chat&...。

export const CATEGORY_PATHS = {
  project: '/project',
  agent: '/agent',
  ontology: '/ontology',
  admin: '/admin',
};

const CATEGORY_SET = new Set(Object.keys(CATEGORY_PATHS));

/// Page key → canonical { category, hash } (`hash === ''` marks the category's default home page).
export const PAGE_ROUTES = {
  project: { category: 'project', hash: '' },
  projectTags: { category: 'project', hash: 'tags' },
  brain: { category: 'agent', hash: '' },
  topics: { category: 'agent', hash: 'topics' },
  schedules: { category: 'agent', hash: 'schedules' },
  dag: { category: 'agent', hash: 'dag' },
  todos: { category: 'agent', hash: 'todos' },
  team: { category: 'agent', hash: 'team' },
  chat: { category: 'agent', hash: 'chat' },
  agents: { category: 'agent', hash: 'agents' },
  ontologyGraph: { category: 'ontology', hash: '' },
  ontologyEntities: { category: 'ontology', hash: 'entities' },
  ontologyTypes: { category: 'ontology', hash: 'types' },
  ontologyRelationships: { category: 'ontology', hash: 'relationships' },
  ontologyFreshness: { category: 'ontology', hash: 'freshness' },
  nodes: { category: 'admin', hash: '' },
  operators: { category: 'admin', hash: 'operators' },
  users: { category: 'admin', hash: 'users' },
};

const CATEGORY_HOME_PAGE = {
  project: 'project',
  agent: 'brain',
  ontology: 'ontologyGraph',
  admin: 'nodes',
};

/// Accepted #segment aliases per category (lowercase).
const HASH_SEGMENT_TO_PAGE = {
  project: {
    overview: 'project',
    project: 'project',
    tags: 'projectTags',
    projecttags: 'projectTags',
  },
  agent: {
    brain: 'brain',
    topics: 'topics',
    executions: 'topics',
    schedules: 'schedules',
    dag: 'dag',
    todos: 'todos',
    team: 'team',
    chat: 'chat',
    agents: 'agents',
  },
  ontology: {
    graph: 'ontologyGraph',
    ontologygraph: 'ontologyGraph',
    entities: 'ontologyEntities',
    ontologyentities: 'ontologyEntities',
    types: 'ontologyTypes',
    ontologytypes: 'ontologyTypes',
    relationships: 'ontologyRelationships',
    ontologyrelationships: 'ontologyRelationships',
    freshness: 'ontologyFreshness',
    ontologyfreshness: 'ontologyFreshness',
  },
  admin: {
    nodes: 'nodes',
    operators: 'operators',
    users: 'users',
  },
};

/// Extract the leading route token from `#chat?node=n1` / `#chat&node=n1` / `#dag` → `'chat'` / `'dag'`.
/// Returns `''` for key=value entity fragments such as `#project=pg-1` or `#execution=e1`.
export function hashRouteToken(hash = '') {
  const raw = String(hash || '').replace(/^#/, '').trim();
  if (!raw) return '';
  const head = raw.split(/[?&]/)[0];
  if (!head || head.includes('=')) return '';
  return head.toLowerCase();
}

/// Split pathname into `{ basePrefix, category }` while preserving reverse-proxy subpaths:
///   `/project` → `{ basePrefix: '', category: 'project' }`
///   `/console/agent/` → `{ basePrefix: '/console', category: 'agent' }`
///   `/` → `{ basePrefix: '', category: null }`
///   `/console/` → `{ basePrefix: '/console', category: null }`
export function splitBaseAndCategory(pathname = '/') {
  const clean = String(pathname || '/').replace(/\/+$/, '') || '/';
  if (clean === '/') return { basePrefix: '', category: null };
  const idx = clean.lastIndexOf('/');
  const last = clean.slice(idx + 1).toLowerCase();
  if (CATEGORY_SET.has(last)) {
    const prefix = clean.slice(0, idx);
    return { basePrefix: prefix, category: last };
  }
  return { basePrefix: clean, category: null };
}

/// Resolve a URL pathname + hash to an explicit SPA page key, or `null` when
/// the URL is a bare root `/` (allowing localStorage fallback).
export function parseCategoryRoute(pathname = '/', hash = '') {
  const { category } = splitBaseAndCategory(pathname);
  const token = hashRouteToken(hash);
  if (category) {
    if (token && HASH_SEGMENT_TO_PAGE[category]?.[token]) {
      return HASH_SEGMENT_TO_PAGE[category][token];
    }
    return CATEGORY_HOME_PAGE[category] || null;
  }
  // Root `/` with `#chat` (bare shorthand) resolves directly to `chat`.
  if (token === 'chat') return 'chat';
  return null;
}

/// Build the canonical relative href for a page key, preserving any reverse-proxy
/// base prefix and dropping entity/chat deep-link params from previous pages.
export function buildPageHref(page, currentHref = 'http://localhost/', extraHash = '') {
  const route = PAGE_ROUTES[page];
  const url = new URL(currentHref, 'http://localhost/');
  if (!route) return url.pathname + url.search + url.hash;
  const { basePrefix } = splitBaseAndCategory(url.pathname);
  const nextPath = `${basePrefix}${CATEGORY_PATHS[route.category]}`;

  // Strip navigation-owned query params while preserving unrelated query keys.
  const query = new URLSearchParams(url.search);
  ['execution', 'execution_kind', 'brain_run', 'project', 'initiative', 'todo', 'page', 'node', 'mode', 'new', 'session']
    .forEach((k) => query.delete(k));

  const cleanExtra = String(extraHash || '').replace(/^#/, '');
  const hashBody = cleanExtra || route.hash;
  const qStr = query.toString();
  return `${nextPath}${qStr ? `?${qStr}` : ''}${hashBody ? `#${hashBody}` : ''}`;
}

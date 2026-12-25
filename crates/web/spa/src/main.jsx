// main.jsx — app shell: antd Layout with brand Header + connection badge,
// left Sider (page Menu scoped to the active category), Content switching per
// page, and the login gate. The whole navigation derives from nav.js
// NAV_CATEGORIES: the header brand opens the first-level category tabs
// (hover/click, shell/brandNav.jsx — picking one lands on the category
// home), the Sider scopes to the pages of `page`'s category, and mobile
// renders the same two levels as scrollable tabs + Select. The active
// category is derived from `page` itself, so there is no second navigation
// state to keep in sync.
// The last explicitly chosen page is mirrored to localStorage through the
// usehooks-ts `useLocalStorage` hook (nav.js NAV_STORAGE_KEY) and restored
// pre-paint on mount, so 项目 / Agent / 节点 selections survive a reload.
// Visual identity lives in theme.js (antd ThemeConfig) + app.css --oc-*;
// no component here carries an inline color.
//
// The shell is wrapped in antd <App> so context-held message/notification/
// modal APIs see the theme and the zh-CN locale; panels reach it through
// ui/appMessage.js useMessage() (which falls back to the static API when a
// DOM test mounts one standalone). component={false} keeps it a Fragment:
// no extra .ant-app div between #root and .fleet-root, so the 100vh flex
// chain and every existing landmark query stay byte-identical.

import { Alert, App as AntdApp, Badge, Button, ConfigProvider, Layout, Menu, Select, Tooltip, Typography } from 'antd';
import { MenuFoldOutlined, MenuUnfoldOutlined } from '@ant-design/icons';
import zhCN from 'antd/locale/zh_CN';
import dayjs from 'dayjs';
import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import 'dayjs/locale/zh-cn';
import { useLocalStorage } from 'usehooks-ts';
import { apiGet } from './api.js';
const LazyLoginModal = lazy(() => import('./login.jsx').then((m) => ({ default: m.LoginModal })));
import { useServerAuth } from './access/useServerAuth.js';
import './app.css';
import {
  ALL_PAGES,
  allowedPages,
  categoryHome,
  menuItemsOf,
  NAV_STORAGE_KEY,
  selectItemsOf,
  visibleCategories,
  withCurrentPage,
} from './nav.js';
import { PANELS } from './shell/panels.jsx';
import { BrandNavMenu } from './shell/brandNav.jsx';
import { CategoryTabs } from './shell/categoryTabs.jsx';
import { ShellNavContext } from './shell/shellNavContext.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from './ui/useMediaQuery.js';
import { useVisualViewport } from './ui/useVisualViewport.js';
import { clearCredentials, setState, setIdentity, useStore } from './store.js';
import { normalizeNotice } from './notice.js';
import { theme } from './theme.js';
import { bootUrlCredential } from './boot.js';
import { DraftGuardProvider, useDraftGuard } from './ontology/navigation/DraftGuard';
import { linkedPage } from './fleet/navigation/links.js';
import { useLinkedLocation } from './fleet/navigation/location.js';
import { pushLocation, replaceLocation } from './fleet/navigation/history.js';
import { buildPageHref } from './shell/router.js';
import { withChatFullscreen } from './chat/chatDeepLink.js';

// zh-CN everywhere: antd built-ins (Modal/Popconfirm buttons) + dayjs
// relative dates (fromNow lands in iteration 3).
dayjs.locale('zh-cn');

const { Header, Sider, Content } = Layout;
const { Text } = Typography;

const CONN_BADGE = {
  ok: { status: 'success', text: '已连接' },
  fail: { status: 'error', text: '连接断开' },
  init: { status: 'default', text: '未连接' },
};

function ConnectionBadge() {
  const { conn } = useStore();
  const b = CONN_BADGE[conn] || CONN_BADGE.init;
  return <Badge status={b.status} text={b.text} />;
}

/// Server base readout for the Header. Empty base = same-origin requests,
/// which is the default embedded deployment; spell that out instead of an
/// awkward blank chip.
function ServerBase() {
  const { base } = useStore();
  const sameOrigin = !base;
  return (
    <Tooltip title={sameOrigin ? '使用同源请求（未配置外部地址）' : 'API 请求指向该地址'}>
      <Text type="secondary" style={{ fontSize: 12 }}>{sameOrigin ? '同源' : base}</Text>
    </Tooltip>
  );
}

/// identity.role → 中文标签（GET /api/me 的词表：admin/root/user）。
const ROLE_LABELS = { admin: '管理员', editor: '可编辑', viewer: '只读' };

/// Authenticated identity readout for the Header: 「name · 角色」; nothing
/// before the login probe resolves an identity.
function IdentityBadge() {
  const { identity } = useStore();
  if (!identity?.name) {
    return null;
  }
  return <Text type="secondary" style={{ fontSize: 12 }}>{identity.name} · {ROLE_LABELS[identity.role] || identity.role}</Text>;
}

function PageBody({ page, onNotice }) {
  const Panel = PANELS[page] || PANELS.chat;
  return <Panel onNotice={onNotice} />;
}

/// Pages whose panels render bare flex surfaces (no Card of their own).
/// They get a white sheet (.fleet-sheet) docked to the viewport bottom:
/// Content drops its own bottom padding (fleet-content--flush) and the sheet
/// squares off its bottom corners, so the panel reads as flush with the
/// screen edge. Card-bearing pages float their own white surfaces directly
/// inside the padded pane.
const SHEET_PAGES = new Set(['chat']);

export function FleetShell() {
  const { base, token, page, identity } = useStore();
  const authEnabled = useServerAuth();
  const canConnect = authEnabled === false || !!token;
  const draftGuard = useDraftGuard();
  const linkedLocation = useLinkedLocation();
  const linkedRoutePage = linkedLocation.execution || linkedLocation.project ? linkedLocation.page : null;
  // 项目 / Agent / 节点 分类选择的持久化：显式导航（goPage）经 usehooks-ts 的
  // useLocalStorage 把所选页写入 `oc_nav_page`（键与校验集都在 nav.js）；重新
  // 挂载时在首帧绘制前恢复进 store——useLayoutEffect 先于绘制执行，默认页不
  // 闪现。执行地址与 brain_run 优先于存储值；ALL_PAGES 之外的陌生/损坏值一律忽略。
  // localStorage 的读写全部在 hook 库内完成，本文件不自管 getItem/setItem。
  const [storedPage, setStoredPage] = useLocalStorage(NAV_STORAGE_KEY, null);
  useLayoutEffect(() => {
    const deepLink = linkedPage(window.location.search, window.location.hash, window.location.pathname);
    if (deepLink && deepLink !== page) setState({ page: deepLink });
    if (!deepLink && ALL_PAGES.includes(storedPage) && storedPage !== page) {
      setState({ page: storedPage });
    }
    // 引导只做一次：后续 page 变化由 goPage 单向镜像，恢复不回环。
  }, []);
  useEffect(() => {
    if (linkedLocation.page) {
      setState({ page: linkedLocation.page });
    }
  }, [linkedLocation.href]);
  useEffect(() => {
    if (linkedRoutePage && page !== linkedRoutePage) {
      setState({ page: linkedRoutePage });
    }
  }, [linkedRoutePage, linkedLocation.execution?.id, linkedLocation.project, page]);
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  useVisualViewport({ enabled: narrow });
  const [navCollapsed, setNavCollapsed] = useState(false);
  // Panel→shell notices carry {type, text} (notice.js); normalizeNotice
  // keeps legacy bare-string call sites safe. Empty text (the onNotice('')
  // clear convention) renders nothing.
  const [notice, setNotice] = useState(null);
  // 后台管理抽屉（平台用户），仅 admin 身份可见入口。
  const [identityError, setIdentityError] = useState('');
  const [identityRevision, setIdentityRevision] = useState(0);
  // Stable identity: panels key useCallback/useEffect deps on onNotice — a
  // fresh inline arrow per render would re-arm their load effects forever.
  const notify = useCallback((v) => setNotice(normalizeNotice(v)), []);
  // Permission-scoped IA (nav.js): non-admin identities only ever see the
  // Agent category's 全部执行 page; a stored page outside the allowed set
  // renders the topics panel instead (highlight never dangles).
  const visible = visibleCategories(identity);
  const allowed = allowedPages(identity);
  const routedPage = linkedRoutePage || page;
  const shownPage = allowed.includes(routedPage) ? routedPage : 'project';
  const category = visible.find((c) => c.items.some((i) => i.page === shownPage)) || visible[0];
  const categoryOptions = visible.map((c) => ({ value: c.key, label: c.label }));

  // Explicit navigation (header brand menu, Sider Menu, mobile tabs/Select)
  // is the single writer of the persisted selection; programmatic jumps keep
  // the store-only semantics they already had.
  const goPage = (key) => {
    if (key !== shownPage) draftGuard.run(() => {
      pushLocation(buildPageHref(key, window.location.href));
      setStoredPage(key);
      setState({ page: key });
    });
  };

  // Refresh / link-login sessions start with a stored token but no identity
  // (the store never persists /api/me): probe once per token so the badge,
  // admin entries, and role-scoped nav survive a reload without re-login.
  // A 401 clears the credential via api.js (login modal reopens); other
  // failures keep the shell and surface through the connection badge.
  useEffect(() => {
    if (!canConnect) {
      return undefined;
    }
    let live = true;
    setIdentityError('');
    apiGet('/api/me')
      .then((me) => {
        if (live) {
          if (typeof me?.name !== 'string' || !me.name || !['admin', 'editor', 'viewer'].includes(me.role)) throw new Error('登录身份响应格式错误，请重试');
          setIdentityError('');
          setIdentity(me);
        }
      })
      .catch((failure) => { if (live) setIdentityError(failure.message); });
    return () => {
      live = false;
    };
  }, [base, token, canConnect, identityRevision]);

  const chatFullscreen = Boolean(shownPage === 'chat' && canConnect && identity && linkedLocation.chat?.fullscreen);
  const immersiveChat = Boolean((narrow || chatFullscreen) && shownPage === 'chat' && canConnect && identity);
  const toggleChatFullscreen = useCallback((next) => {
    const enabled = typeof next === 'boolean' ? next : !chatFullscreen;
    replaceLocation(withChatFullscreen(window.location.href, enabled));
  }, [chatFullscreen]);
  const shellNavValue = {
    categories: visible,
    shownPage,
    onNavigate: goPage,
    authEnabled,
    onLogout: () => draftGuard.run(clearCredentials),
    chatFullscreen,
    onToggleChatFullscreen: toggleChatFullscreen,
  };
  const rootClassName = [
    'fleet-root',
    immersiveChat ? 'fleet-root--chat-immersive' : '',
    chatFullscreen ? 'fleet-root--chat-fullscreen' : '',
  ].filter(Boolean).join(' ');

  return (
      <div className={rootClassName}>
        <Layout className="fleet-layout">
          {!immersiveChat ? (
            <Header className="fleet-header">
              <BrandNavMenu categories={visible} selectedPage={shownPage} onNavigate={goPage} />
              <div className="fleet-header-side">
                <ConnectionBadge />
                <ServerBase />
                <IdentityBadge />
                {authEnabled !== false && <Button size="small" type="text" onClick={() => draftGuard.run(clearCredentials)}>退出</Button>}
              </div>
            </Header>
          ) : null}
          <Layout style={{ minHeight: 0 }}>
            {identity && !chatFullscreen && <Sider
              className="fleet-sidebar"
              width={200}
              collapsedWidth={64}
              collapsible
              collapsed={navCollapsed}
              onCollapse={setNavCollapsed}
              trigger={null}
              theme="light"
            >
              <Menu
                id="fleet-page-menu"
                mode="inline"
                theme="light"
                selectedKeys={[shownPage]}
                aria-label={`${category.label}页面导航`}
                items={withCurrentPage(menuItemsOf(category.items), shownPage)}
                onClick={({ key }) => goPage(key)}
                style={{ borderRight: 0 }}
              />
              <Button
                className="fleet-nav-toggle"
                type="text"
                icon={navCollapsed ? <MenuUnfoldOutlined /> : <MenuFoldOutlined />}
                aria-label={navCollapsed ? '展开菜单' : '收起菜单'}
                aria-expanded={!navCollapsed}
                aria-controls="fleet-page-menu"
                title={navCollapsed ? '展开菜单' : '收起菜单'}
                onClick={() => setNavCollapsed((value) => !value)}
              >
                {navCollapsed ? null : '收起菜单'}
              </Button>
            </Sider>}
            <Content className={SHEET_PAGES.has(shownPage) ? 'fleet-content fleet-content--flush' : 'fleet-content'}>
              {identity && !immersiveChat && <CategoryTabs
                className="fleet-mobile-nav"
                value={category.key}
                options={categoryOptions}
                onChange={(v) => goPage(categoryHome(v))}
              />}
              {identity && !immersiveChat && <Select
                className="fleet-mobile-nav"
                aria-label="页面导航"
                value={shownPage}
                options={selectItemsOf(category.items)}
                onChange={goPage}
              />}
              {notice && notice.text ? (
                <Alert
                  className="fleet-notice"
                  type={notice.type}
                  showIcon
                  closable={{ 'aria-label': '关闭' }}
                  title={notice.text}
                  onClose={() => setNotice(null)}
                />
              ) : null}
              {canConnect && !identity && <Alert type={identityError ? 'error' : 'info'} showIcon title={identityError ? `身份确认失败：${identityError}` : '正在确认登录身份…'}
                action={identityError ? <Button onClick={() => { setIdentityError(''); setIdentityRevision((value) => value + 1); }}>重试身份确认</Button> : null} />}
              {canConnect && identity ? (
                <div className={SHEET_PAGES.has(shownPage) ? 'fleet-sheet' : undefined}>
                  <ShellNavContext.Provider value={shellNavValue}>
                    <PageBody page={shownPage} onNotice={notify} />
                  </ShellNavContext.Provider>
                </div>
              ) : null}
            </Content>
          </Layout>
        </Layout>
        {authEnabled === true && !token ? (
          <Suspense fallback={null}>
            <LazyLoginModal open onConnected={() => setNotice(null)} />
          </Suspense>
        ) : null}
      </div>
  );
}

function App() {
  return <ConfigProvider theme={theme} locale={zhCN}>
    <AntdApp component={false}><DraftGuardProvider><FleetShell /></DraftGuardProvider></AntdApp>
  </ConfigProvider>;
}

export default App;

// Link login bootstraps BEFORE mount (see boot.js — stale-token 401 race).
bootUrlCredential();

// Mount the app — without this the shell serves an empty #root in every
// browser (caught by real-browser acceptance, guarded by an html.rs test).
const rootEl = document.getElementById('root');
if (rootEl) createRoot(rootEl).render(<App />);

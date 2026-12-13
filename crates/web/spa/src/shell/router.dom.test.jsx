// @vitest-environment jsdom
// 一级分类路径路由（/project、/agent、/ontology、/admin）与 /agent#chat 参数路由 DOM 回归测试。
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { clearCredentials, getState, mountApp, setCredentials, setState } from '../test/appShell.jsx';
import { NAV_STORAGE_KEY } from '../nav.js';

const jsonResponse = (body) => Promise.resolve({
  ok: true,
  status: 200,
  json: () => Promise.resolve(body),
  text: () => Promise.resolve(JSON.stringify(body)),
});

const NODES = [
  { id: 'node-id-02', name: 'node02', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } },
  { id: 'node-id-04', name: 'node04', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } },
];

beforeEach(() => {
  window.history.replaceState(null, '', '/');
  localStorage.clear();
  clearCredentials();
  setState({ page: 'nodes', nodes: [], conn: 'init' });
  vi.stubGlobal('fetch', vi.fn((input) => {
    const url = typeof input === 'string' ? input : String((input && input.url) || '');
    if (url.includes('/api/auth/status')) return jsonResponse({ enabled: true });
    if (url.includes('/api/me')) return jsonResponse({ name: 'smoke', role: 'admin' });
    if (url.includes('/api/nodes') && url.includes('/dialogs')) return jsonResponse({ dialogs: [] });
    if (url.includes('/api/nodes')) return jsonResponse({ nodes: NODES });
    if (url.includes('/api/project/overview')) return jsonResponse({ goals: [], backlog: [] });
    if (url.includes('/api/skills')) return jsonResponse({ skills: [] });
    if (url.includes('/api/agents')) return jsonResponse({ agents: [] });
    if (url.includes('/api/workspace/files')) return jsonResponse({ files: [] });
    if (url.includes('/api/ontology/')) {
      return jsonResponse({
        envs: [{ id: 'default', name: 'default' }],
        items: [],
        types: [],
        directories: [],
        entities: [],
        relationships: [],
        nodes: [],
        edges: [],
        total: 0,
      });
    }
    if (url.includes('/api/users')) return jsonResponse({ users: [] });
    return jsonResponse({});
  }));
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('Category pathname router and /agent#chat parameter route', () => {
  it('loads /agent#chat directly over a stale saved page and binds node by name', async () => {
    localStorage.setItem(NAV_STORAGE_KEY, JSON.stringify('project'));
    window.history.replaceState(null, '', '/agent#chat?node=node04&mode=operator&new=1');
    setCredentials('smoke-token', '');
    await mountApp();
    await screen.findByText('smoke · 管理员');
    expect(getState().page).toBe('chat');
    await waitFor(() => expect(localStorage.getItem('oc_chat_node')).toBe('node-id-04'));
  });

  it('loads /project, /ontology#entities, and /admin#users directly by URL', async () => {
    localStorage.setItem(NAV_STORAGE_KEY, JSON.stringify('chat'));
    setCredentials('smoke-token', '');

    window.history.replaceState(null, '', '/project');
    const v1 = await mountApp();
    await screen.findByText('smoke · 管理员');
    expect(getState().page).toBe('project');
    v1.unmount();

    window.history.replaceState(null, '', '/ontology#entities');
    const v2 = await mountApp();
    await screen.findByText('smoke · 管理员');
    expect(getState().page).toBe('ontologyEntities');
    v2.unmount();

    window.history.replaceState(null, '', '/admin#users');
    const v3 = await mountApp();
    await screen.findByText('smoke · 管理员');
    expect(getState().page).toBe('users');
    v3.unmount();

    window.history.replaceState(null, '', '/admin#operators');
    await mountApp();
    await screen.findByText('smoke · 管理员');
    expect(getState().page).toBe('operators');
  });

  it('updates browser URL to /project, /agent, /agent#chat, /ontology, and /admin on menu navigation', async () => {
    setCredentials('smoke-token', '');
    window.history.replaceState(null, '', '/');
    await mountApp();
    await screen.findByText('smoke · 管理员');

    const brand = screen.getByRole('button', { name: /Opencoder Fleet.*打开一级导航/ });
    fireEvent.click(brand);
    let panel = await screen.findByRole('navigation', { name: '一级导航' });
    fireEvent.click(within(panel).getByRole('menuitem', { name: '项目' }));
    expect(window.location.pathname).toBe('/project');
    expect(window.location.hash).toBe('');

    fireEvent.click(brand);
    panel = await screen.findByRole('navigation', { name: '一级导航' });
    fireEvent.click(within(panel).getByRole('menuitem', { name: 'Agent' }));
    expect(window.location.pathname).toBe('/agent');
    expect(window.location.hash).toBe('');

    const sider = document.getElementById('fleet-page-menu');
    fireEvent.click(within(sider).getByRole('menuitem', { name: /^Agent$/ }));
    expect(window.location.pathname).toBe('/agent');
    expect(window.location.hash).toBe('#chat');

    fireEvent.click(brand);
    panel = await screen.findByRole('navigation', { name: '一级导航' });
    fireEvent.click(within(panel).getByRole('menuitem', { name: 'Ontology' }));
    expect(window.location.pathname).toBe('/ontology');
    expect(window.location.hash).toBe('');

    fireEvent.click(brand);
    panel = await screen.findByRole('navigation', { name: '一级导航' });
    fireEvent.click(within(panel).getByRole('menuitem', { name: '后台管理' }));
    expect(window.location.pathname).toBe('/admin');
    expect(window.location.hash).toBe('');
  });
});

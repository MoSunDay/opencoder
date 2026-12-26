// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { App as AntdApp, ConfigProvider } from 'antd';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { strayRoots } = vi.hoisted(() => ({ strayRoots: [] }));
vi.mock('react-dom/client', async (importOriginal) => {
  const actual = await importOriginal();
  return {
    ...actual,
    createRoot: (...args) => {
      const root = actual.createRoot(...args);
      strayRoots.push(root);
      return root;
    },
  };
});

import '../test/setup-dom.js';
import { DraftGuardProvider } from '../ontology/navigation/DraftGuard';
import { FleetShell } from '../main.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { NARROW_SCREEN_QUERY } from '../ui/useMediaQuery.js';

for (const root of strayRoots.splice(0, strayRoots.length)) {
  root.unmount();
}

vi.mock('../api.js', () => ({
  apiGet: vi.fn(() => Promise.resolve({})),
  apiPost: vi.fn(() => Promise.resolve({})),
  apiPatch: vi.fn(() => Promise.resolve({})),
  apiDel: vi.fn(() => Promise.resolve({})),
  authFetch: vi.fn(() => Promise.resolve({})),
}));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

function installMatchMedia(initialNarrow) {
  const listeners = new Set();
  const state = { narrow: initialNarrow };
  vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({
    get matches() { return query === NARROW_SCREEN_QUERY && state.narrow; },
    media: query,
    addEventListener: (_e, fn) => listeners.add(fn),
    removeEventListener: (_e, fn) => listeners.delete(fn),
    addListener: (fn) => listeners.add(fn),
    removeListener: (fn) => listeners.delete(fn),
  }));
  return {
    setNarrow(next) {
      state.narrow = next;
      act(() => {
        for (const fn of listeners) fn({ matches: next, media: NARROW_SCREEN_QUERY });
      });
    },
  };
}

function renderShell() {
  return render(
    <ConfigProvider>
      <AntdApp component={false}>
        <DraftGuardProvider>
          <FleetShell />
        </DraftGuardProvider>
      </AntdApp>
    </ConfigProvider>,
  );
}

beforeEach(() => {
  window.history.replaceState(null, '', '/');
  vi.resetAllMocks();
  localStorage.clear();
  localStorage.setItem('oc_nav_page', JSON.stringify('chat'));
  setState({
    base: '',
    token: 't-test',
    conn: 'ok',
    page: 'chat',
    identity: { name: 'admin', role: 'admin' },
    nodes: [],
  });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/auth/status') return { enabled: false };
    if (path === '/api/health') return { auth_enabled: false };
    if (path === '/api/me') return { name: 'admin', role: 'admin' };
    if (path === '/api/nodes') return { nodes: [{ id: 'n1', name: 'n1', online: true, kinds: ['operator'], snapshot: { ready: true } }] };
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: [] };
    if (path === '/api/agents') return { agents: [] };
    if (path.startsWith('/api/skills')) return { skills: [] };
    if (path.startsWith('/api/workspace/files')) return { files: [] };
    if (path.startsWith('/api/project/')) return { goals: [], initiatives: [], todos: [], tags: [], people: [] };
    return {};
  });
  apiPost.mockResolvedValue({ ok: true });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('immersive mobile chat shell', () => {
  it('hides platform header and mobile nav on narrow chat page and moves page switching into the chat drawer', async () => {
    const media = installMatchMedia(true);
    const { container } = renderShell();

    await waitFor(() => expect(container.querySelector('.fleet-root--chat-immersive')).toBeTruthy());
    expect(container.querySelector('.fleet-header')).toBeNull();
    expect(container.querySelector('.fleet-mobile-nav')).toBeNull();
    await waitFor(() => expect(container.querySelector('.oc-chat-mobile-topbar')).toBeTruthy(), { timeout: 5000 });

    fireEvent.click(screen.getByRole('button', { name: /^会话 \d+$/ }));
    const drawer = await screen.findByRole('dialog');
    fireEvent.click(within(drawer).getByText('切换页面'));
    expect(await within(drawer).findByText(/admin \(管理员\)/)).toBeTruthy();

    fireEvent.click(within(drawer).getByRole('button', { name: 'Overview' }));
    await waitFor(() => expect(container.querySelector('.fleet-root--chat-immersive')).toBeNull());
    expect(container.querySelector('.fleet-header')).toBeTruthy();
    expect(container.querySelector('.fleet-mobile-nav')).toBeTruthy();

    setState({ page: 'chat' });
    await waitFor(() => expect(container.querySelector('.fleet-root--chat-immersive')).toBeTruthy());
    media.setNarrow(false);
    await waitFor(() => expect(container.querySelector('.fleet-root--chat-immersive')).toBeNull());
    expect(container.querySelector('.fleet-header')).toBeTruthy();
    expect(container.querySelector('.fleet-sidebar')).toBeTruthy();
  });

  it('keeps desktop layout completely unchanged on wide screens', async () => {
    installMatchMedia(false);
    const { container } = renderShell();
    await waitFor(() => expect(container.querySelector('.fleet-header')).toBeTruthy());
    expect(container.querySelector('.fleet-root--chat-immersive')).toBeNull();
    expect(container.querySelector('.fleet-sidebar')).toBeTruthy();
    expect(container.querySelector('.oc-chat-main .oc-chat-toolbar')).toBeNull();
    await waitFor(() => expect(container.querySelector('.oc-chat-sidebar [aria-label="选择 Operator"]')).toBeTruthy());
  });

  it('desktop fullscreen focus mode (?fullscreen=1) hides platform header & left nav while keeping collapsible task sidebar', async () => {
    installMatchMedia(false);
    window.history.replaceState(null, '', '/agent#chat?fullscreen=1');
    const { container } = renderShell();

    await waitFor(() => expect(container.querySelector('.fleet-root--chat-fullscreen')).toBeTruthy());
    expect(container.querySelector('.fleet-header')).toBeNull();
    expect(container.querySelector('.fleet-sidebar')).toBeNull();
    await waitFor(() => expect(container.querySelector('.oc-chat-sidebar')).toBeTruthy());
    expect(container.querySelector('.oc-chat-sidebar [aria-label="选择 Operator"]')).toBeTruthy();

    // Task sidebar can be collapsed and expanded cleanly inside fullscreen mode.
    fireEvent.click(screen.getByRole('button', { name: '收起任务栏' }));
    await waitFor(() => expect(container.querySelector('.oc-chat-sidebar')).toBeNull());
    fireEvent.click(screen.getByRole('button', { name: '展开任务栏' }));
    await waitFor(() => expect(container.querySelector('.oc-chat-sidebar')).toBeTruthy());

    fireEvent.click(screen.getByRole('button', { name: '退出全屏' }));
    await waitFor(() => expect(container.querySelector('.fleet-root--chat-fullscreen')).toBeNull());
    expect(container.querySelector('.fleet-header')).toBeTruthy();
    expect(container.querySelector('.fleet-sidebar')).toBeTruthy();
    expect(container.querySelector('.oc-chat-sidebar')).toBeTruthy();
    expect(window.location.hash).not.toContain('fullscreen=1');
  });
});

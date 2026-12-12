// @vitest-environment jsdom
import '../test/setup-dom.js';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ExtensionsDrawer } from './extensionsDrawer.jsx';
import { setState } from '../store.js';
import { apiGet, apiPatch } from '../api.js';
import { NARROW_SCREEN_QUERY } from '../ui/useMediaQuery.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPatch: vi.fn() }));

const nodeData = {
  'node-a': {
    skills: [
      { name: 'debug', description: '排查线上异常', enabled: false },
      { name: 'review', description: '代码审阅检查', enabled: true },
    ],
    config: {
      mcp_servers: {
        fs: { enabled: true, command: 'npx', args: ['-y', '@mcp/fs'] },
        docs: { enabled: false, url: 'https://docs.example/sse' },
      },
    },
  },
  'node-b': {
    skills: [{ name: 'deploy', description: '发布脚本', enabled: true }],
    config: {
      mcp_servers: {
        git: { enabled: true, command: 'mcp-git', args: [] },
      },
    },
  },
};

function installMatchMedia(matchesNarrow) {
  window.matchMedia = vi.fn().mockImplementation((query) => ({
    matches: matchesNarrow && query === NARROW_SCREEN_QUERY,
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  }));
}

beforeEach(() => {
  vi.resetAllMocks();
  installMatchMedia(false);
  setState({ nodes: [], identity: { name: 'admin', role: 'admin' } });
  apiGet.mockImplementation(async (path) => {
    const node = path.includes('node-b') ? 'node-b' : 'node-a';
    if (path.startsWith('/api/skills')) return { skills: nodeData[node].skills };
    if (path.startsWith('/api/config')) return nodeData[node].config;
    return {};
  });
  apiPatch.mockResolvedValue({ ok: true });
});

describe('ExtensionsDrawer', () => {
  it('lists skills, filters by query, inserts $skill token, and toggles default injection via PATCH /api/config', async () => {
    const onInsertSkill = vi.fn();
    const onNotice = vi.fn();
    render(
      <ExtensionsDrawer
        open
        initialTab="skill"
        nodeId="node-a"
        onClose={vi.fn()}
        onNotice={onNotice}
        onInsertSkill={onInsertSkill}
      />,
    );

    expect(await screen.findByText('$debug')).toBeTruthy();
    expect(screen.getByText('$review')).toBeTruthy();

    fireEvent.change(screen.getByLabelText('搜索 Skill 或 MCP'), { target: { value: 'debug' } });
    expect(screen.getByText('$debug')).toBeTruthy();
    expect(screen.queryByText('$review')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: /插\s*入/ }));
    expect(onInsertSkill).toHaveBeenCalledWith('debug');

    fireEvent.click(screen.getByRole('switch', { name: '切换 Skill debug' }));
    await waitFor(() => expect(apiPatch).toHaveBeenCalledWith(
      '/api/config?node_id=node-a&scope=repo',
      { skills: { debug: { enabled: true } } },
    ));
    expect(onNotice).toHaveBeenCalledWith(expect.objectContaining({ type: 'success' }));
  });

  it('persists MCP server toggle under selected scope and shows transport summary', async () => {
    const onNotice = vi.fn();
    render(
      <ExtensionsDrawer
        open
        initialTab="mcp"
        nodeId="node-a"
        onClose={vi.fn()}
        onNotice={onNotice}
      />,
    );

    expect(await screen.findByText('npx -y @mcp/fs')).toBeTruthy();
    expect(screen.getByText('https://docs.example/sse')).toBeTruthy();

    fireEvent.mouseDown(screen.getByLabelText('扩展配置作用域').closest('.ant-select'));
    fireEvent.click(await screen.findByText('全局 (global)', { selector: '.ant-select-item-option-content' }));

    fireEvent.click(screen.getByRole('switch', { name: '切换 MCP fs' }));
    await waitFor(() => expect(apiPatch).toHaveBeenCalledWith(
      '/api/config?node_id=node-a&scope=global',
      { mcp_servers: { fs: { enabled: false } } },
    ));
    expect(onNotice).toHaveBeenCalledWith(expect.objectContaining({ type: 'success' }));
  });

  it('degrades to read-only browsing for viewer role and disables toggle switches', async () => {
    setState({ identity: { name: 'guest', role: 'viewer' } });
    render(<ExtensionsDrawer open initialTab="mcp" nodeId="node-a" onClose={vi.fn()} />);

    expect(await screen.findByText(/只读模式/)).toBeTruthy();
    const sw = await screen.findByRole('switch', { name: '切换 MCP fs' });
    expect(sw.disabled || sw.getAttribute('aria-disabled') === 'true').toBe(true);
    fireEvent.click(sw);
    expect(apiPatch).not.toHaveBeenCalled();
  });

  it('refreshes catalog on node switch and drops stale responses from the previous node', async () => {
    let resolveStaleSkills;
    apiGet.mockImplementation((path) => {
      if (path === '/api/skills?node_id=node-a') {
        return new Promise((resolve) => { resolveStaleSkills = resolve; });
      }
      if (path === '/api/skills?node_id=node-b') {
        return Promise.resolve({ skills: nodeData['node-b'].skills });
      }
      if (path.startsWith('/api/config')) {
        const node = path.includes('node-b') ? 'node-b' : 'node-a';
        return Promise.resolve(nodeData[node].config);
      }
      return Promise.resolve({});
    });

    const { rerender } = render(<ExtensionsDrawer open initialTab="skill" nodeId="node-a" onClose={vi.fn()} />);
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/skills?node_id=node-a'));

    rerender(<ExtensionsDrawer open initialTab="skill" nodeId="node-b" onClose={vi.fn()} />);
    expect(await screen.findByText('$deploy')).toBeTruthy();

    // Late resolution from node-a must not overwrite node-b.
    resolveStaleSkills({ skills: nodeData['node-a'].skills });
    await Promise.resolve();
    expect(screen.getByText('$deploy')).toBeTruthy();
    expect(screen.queryByText('$debug')).toBeNull();
  });

  it('renders mobile bottom sheet on narrow screens and shows retryable load error on failure', async () => {
    installMatchMedia(true);
    let failOnce = true;
    apiGet.mockImplementation(async (path) => {
      if (path.startsWith('/api/skills') && failOnce) {
        failOnce = false;
        throw new Error('skill backend down');
      }
      if (path.startsWith('/api/skills')) return { skills: nodeData['node-a'].skills };
      return nodeData['node-a'].config;
    });

    render(<ExtensionsDrawer open initialTab="skill" nodeId="node-a" onClose={vi.fn()} />);
    expect(await screen.findByText('skill backend down')).toBeTruthy();
    expect(document.querySelector('.oc-chat-bottom-sheet')).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: /重\s*试/ }));
    expect(await screen.findByText('$debug')).toBeTruthy();
  });
});

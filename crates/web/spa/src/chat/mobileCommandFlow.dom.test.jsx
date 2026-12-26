// @vitest-environment jsdom
import '../test/setup-dom.js';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { COARSE_POINTER_QUERY, NARROW_SCREEN_QUERY } from '../ui/useMediaQuery.js';
import { setState } from '../store.js';
import { apiGet, apiPatch, apiPost } from '../api.js';
import { openStream } from '../sse.js';

vi.mock('../api.js', () => ({
  apiGet: vi.fn(),
  apiPost: vi.fn(),
  apiPatch: vi.fn(),
  apiDel: vi.fn(),
  authFetch: vi.fn(),
}));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

function installMobileEnv() {
  return vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({
    matches: query === NARROW_SCREEN_QUERY || query === COARSE_POINTER_QUERY,
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  }));
}

const nodes = [{ id: 'n1', name: 'node04', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } }];
const sampleConfig = {
  modes: {
    shared: { max_tokens: 4096 },
    act: { reasoning_effort: 'high', multimodal: false, ultra: false },
    plan: {},
  },
};

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  installMobileEnv();
  setState({ nodes: [], identity: { name: 'admin', role: 'admin' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.startsWith('/api/nodes/n1/dialogs')) {
      return {
        dialogs: [
          { session_id: 's-run', title: '运行中的命令' },
          { session_id: 's-idle', title: '空闲会话' },
        ],
      };
    }
    if (path === '/api/sessions/s-run') {
      return { draining: true, meta: { agent: 'act', model: 'main/model' }, messages: [] };
    }
    if (path === '/api/sessions/s-idle') {
      return { draining: false, meta: { agent: 'act', model: 'main/model' }, messages: [] };
    }
    if (path === '/api/sessions/s-run/bg') {
      return { shells: [{ id: 'bg-1', command: 'cargo test', status: 'running' }] };
    }
    if (path === '/api/sessions/s-idle/bg') return { shells: [] };
    if (path.endsWith('/subagents')) return { tasks: [] };
    if (path.endsWith('/seq')) return { seq: 1 };
    if (path.startsWith('/api/config/envs')) return { envs: [], active: null, source: 'none' };
    if (path.startsWith('/api/config')) return sampleConfig;
    if (path.startsWith('/api/skills')) return { skills: [] };
    if (path.startsWith('/api/agents')) return { agents: [] };
    if (path.startsWith('/api/workspace/files')) return { files: [] };
    return {};
  });
  apiPost.mockResolvedValue({ ok: true });
  apiPatch.mockResolvedValue({ ok: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('Mobile phone end-to-end command dispatch workflow', () => {
  it('supports 1-tap config drawer with multimodal/ultra, busy queue/stop, bg drawer, and idle compact', async () => {
    const { container } = render(<ChatPanel />);
    const input = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input.disabled).toBe(false));

    // Compact mobile status strip renders below composer.
    expect(screen.getByRole('status', { name: '移动端会话状态' })).toBeTruthy();

    // 1-tap 配置 opens ConfigEnvDrawer with sticky mobile footer and multimodal/ultra fields.
    fireEvent.click(screen.getByRole('button', { name: '打开配置抽屉' }));
    const cfgDrawer = await screen.findByRole('dialog');
    expect(within(cfgDrawer).getByLabelText('多模态读图')).toBeTruthy();
    expect(within(cfgDrawer).getByLabelText('Ultra Subagent 委派')).toBeTruthy();
    expect(within(cfgDrawer).getByRole('button', { name: '保存配置' })).toBeTruthy();
    fireEvent.click(within(cfgDrawer).getByRole('button', { name: 'Close' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

    // Open running session -> busy quick bar exposes 停止, and typing exposes 排队发送.
    fireEvent.click(screen.getByRole('button', { name: /^会话 \d+$/ }));
    const drawer = await screen.findByRole('dialog');
    fireEvent.click(within(drawer).getByText('运行中的命令'));
    await waitFor(() => expect(openStream).toHaveBeenCalledTimes(1));

    // Queue next command via touch button while busy.
    fireEvent.change(input, { target: { value: '继续跑回归' } });
    fireEvent.click(screen.getByRole('button', { name: '排队发送' }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith(
      '/api/sessions/s-run/prompt',
      expect.objectContaining({ prompt: '继续跑回归', delivery: 'queue' }),
    ));

    // 1-tap 停止 interrupts the running session.
    fireEvent.click(screen.getByRole('button', { name: '中断当前执行' }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/s-run/interrupt'));

    // Switch to idle session -> 1-tap 压缩 posts /compact.
    fireEvent.click(screen.getByRole('button', { name: /^会话 \d+$/ }));
    const drawer2 = await screen.findByRole('dialog');
    fireEvent.click(within(drawer2).getByText('空闲会话'));
    await waitFor(() => expect(screen.getByRole('button', { name: '压缩上下文' })).toBeTruthy());

    fireEvent.click(screen.getByRole('button', { name: '压缩上下文' }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/s-idle/compact'));
  });
});

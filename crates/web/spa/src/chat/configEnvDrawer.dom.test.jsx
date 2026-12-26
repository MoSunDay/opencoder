// @vitest-environment jsdom
import '../test/setup-dom.js';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { ConfigEnvDrawer } from './configEnvDrawer.jsx';
import { ENV_BUSY_FLASH } from './sessionGates.js';
import { setState } from '../store.js';
import { apiGet, apiPatch, apiPost } from '../api.js';
import { openStream } from '../sse.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPatch: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

const sampleConfig = {
  modes: {
    shared: { reasoning_effort: 'medium', max_tokens: 4096, context_limit: 200000 },
    act: { reasoning_effort: 'high', interleaved_thinking: true, max_tokens: 8192, context_limit: 128000, cache_salt: true, multimodal: true, ultra: false },
    plan: { reasoning_effort: 'low', max_tokens: 2048 },
  },
};
const sampleEnvs = {
  envs: [
    { name: 'dev', active: false },
    { name: 'prod', active: true },
  ],
  active: 'prod',
  source: 'repo',
  repo_env: 'prod',
  global_env: null,
};

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  setState({ nodes: [], identity: { name: 'admin', role: 'admin' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes: [{ id: 'n1', name: 'n1', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } }] };
    if (path.startsWith('/api/config/envs')) return sampleEnvs;
    if (path.startsWith('/api/config')) return sampleConfig;
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: [{ session_id: 's1', title: '会话一' }] };
    if (path === '/api/sessions/s1') return { draining: true, meta: { agent: 'act' }, messages: [] };
    if (path.endsWith('/seq')) return { seq: 1 };
    return {};
  });
  apiPatch.mockResolvedValue({ ok: true });
  apiPost.mockResolvedValue({ ok: true });
});

describe('ConfigEnvDrawer', () => {
  it('loads node config and saves Act/Plan generation params under the chosen scope without project.env', async () => {
    const onNotice = vi.fn();
    render(<ConfigEnvDrawer open initialTab="config" nodeId="n1" busy={false} onClose={vi.fn()} onNotice={onNotice} />);
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/config?node_id=n1'));

    const maxTokensInput = await screen.findByLabelText('最大输出 Token');
    expect(maxTokensInput.value).toBe('8192');
    fireEvent.change(maxTokensInput, { target: { value: '16384' } });

    // Switch scope to global and save.
    fireEvent.mouseDown(screen.getByLabelText('保存作用域').closest('.ant-select'));
    fireEvent.click(await screen.findByText('全局 (global)', { selector: '.ant-select-item-option-content' }));
    fireEvent.click(screen.getByRole('button', { name: '保存配置' }));

    await waitFor(() => expect(apiPatch).toHaveBeenCalledWith('/api/config?node_id=n1&scope=global', {
      modes: {
        act: {
          reasoning_effort: 'high',
          interleaved_thinking: true,
          max_tokens: 16384,
          context_limit: 128000,
          cache_salt: true,
          multimodal: true,
          ultra: false,
        },
      },
    }));
    expect(onNotice).toHaveBeenCalledWith(expect.objectContaining({ type: 'success' }));
  });

  it('switches named Env via scope=repo when idle and blocks Env switching when busy', async () => {
    const onNotice = vi.fn();
    const { rerender } = render(
      <ConfigEnvDrawer open initialTab="env" nodeId="n1" busy={false} onClose={vi.fn()} onNotice={onNotice} />,
    );
    expect(await screen.findByText('dev')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '启用 dev' }));
    await waitFor(() => expect(apiPatch).toHaveBeenCalledWith('/api/config?node_id=n1&scope=repo', {
      project: { env: 'dev' },
    }));
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith(expect.objectContaining({ type: 'success' })));
    await waitFor(() => expect(screen.getByRole('button', { name: '启用 dev' }).disabled).toBe(false));

    rerender(<ConfigEnvDrawer open initialTab="env" nodeId="n1" busy onClose={vi.fn()} onNotice={onNotice} />);
    expect(await screen.findByText(ENV_BUSY_FLASH)).toBeTruthy();
    expect(screen.getByRole('button', { name: '启用 dev' }).disabled).toBe(true);
    expect(screen.getByRole('button', { name: '停用当前仓库 Env' }).disabled).toBe(true);
  });

  it('disables editing controls for read-only viewer role and shows real load errors with retry', async () => {
    setState({ identity: { name: 'viewer', role: 'viewer' } });
    render(<ConfigEnvDrawer open initialTab="config" nodeId="n1" busy={false} onClose={vi.fn()} onNotice={vi.fn()} />);
    expect(await screen.findByText(/只读模式/)).toBeTruthy();
    expect(screen.getByLabelText('最大输出 Token').disabled).toBe(true);
    expect(screen.getByRole('button', { name: '保存配置' }).disabled).toBe(true);
    expect(apiPatch).not.toHaveBeenCalled();

    setState({ identity: { name: 'admin', role: 'admin' } });
    apiGet.mockRejectedValueOnce(new Error('当前角色无权执行此操作'));
    render(<ConfigEnvDrawer open initialTab="config" nodeId="n1" busy={false} onClose={vi.fn()} onNotice={vi.fn()} />);
    expect(await screen.findByText('当前角色无权执行此操作')).toBeTruthy();
    expect(screen.getByRole('button', { name: /重\s*试/ })).toBeTruthy();
  });
});

describe('ChatPanel /config and /env command routing & busy gate', () => {
  it('refuses /env while a run is busy with ENV_BUSY_FLASH, while still allowing /config', async () => {
    openStream.mockReturnValue({ abort: vi.fn() });
    const onNotice = vi.fn();
    const { container } = render(<ChatPanel onNotice={onNotice} />);
    fireEvent.click(await screen.findByText('会话一'));
    await waitFor(() => expect(openStream).toHaveBeenCalledOnce());

    const input = container.querySelector('textarea.ant-sender-input');
    fireEvent.change(input, { target: { value: '/env' } });
    const envRow = await waitFor(() => {
      const el = container.querySelector('.oc-chat-command-row[data-cmd="/env"]');
      expect(el).toBeTruthy();
      return el;
    });
    fireEvent.click(envRow);
    expect(onNotice).toHaveBeenCalledWith({ type: 'warning', text: ENV_BUSY_FLASH });
    expect(screen.queryByText('会话配置与命名环境')).toBeNull();

    // /config remains accessible even while running (TUI parity).
    fireEvent.change(input, { target: { value: '/config' } });
    const cfgRow = await waitFor(() => {
      const el = container.querySelector('.oc-chat-command-row[data-cmd="/config"]');
      expect(el).toBeTruthy();
      return el;
    });
    fireEvent.click(cfgRow);
    expect(await screen.findByText('会话配置与命名环境')).toBeTruthy();
  });
});

// @vitest-environment jsdom
import '../test/setup-dom.js';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { BgDrawer } from './bgDrawer.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));

const SHELLS = [
  {
    id: 'bg_run_1',
    bg_id: 'bg_run_1',
    command: 'python3 -m http.server 8000',
    workdir: '/repo',
    pid: 4100,
    status: 'running',
    exit_code: null,
    output_bytes: 1024,
    started_at: Date.now() - 8_000,
    completed_at: null,
    summary: null,
  },
  {
    id: 'bg_done_1',
    bg_id: 'bg_done_1',
    command: 'cargo check',
    workdir: '/repo',
    pid: 4101,
    status: 'completed',
    exit_code: 0,
    output_bytes: 512,
    started_at: Date.now() - 20_000,
    completed_at: Date.now() - 12_000,
    summary: 'Finished dev profile',
  },
];

beforeEach(() => {
  vi.resetAllMocks();
  setState({ identity: { name: 'editor', role: 'editor' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/sessions/s1/bg') return { shells: SHELLS };
    if (path === '/api/sessions/s1/bg/bg_run_1/output?offset=1&limit=200') {
      return {
        id: 'bg_run_1',
        status: 'running',
        exit_code: null,
        total_lines: 250,
        offset: 1,
        limit: 200,
        content: 'serving line 1\nserving line 2',
        has_more: true,
      };
    }
    if (path === '/api/sessions/s1/bg/bg_run_1/output?offset=201&limit=200') {
      return {
        id: 'bg_run_1',
        status: 'running',
        exit_code: null,
        total_lines: 250,
        offset: 201,
        limit: 200,
        content: 'serving line 201',
        has_more: false,
      };
    }
    return {};
  });
  apiPost.mockResolvedValue({ ok: true });
});

describe('BgDrawer (/bg)', () => {
  it('renders merged list, paginates output, and executes two-click cancel confirm', async () => {
    const onNotice = vi.fn();
    render(<BgDrawer open sessionId="s1" liveTurns={[]} onClose={vi.fn()} onNotice={onNotice} />);

    expect(await screen.findByText('bg_run_1')).toBeTruthy();
    expect(screen.getByText('bg_done_1')).toBeTruthy();
    expect(screen.getByText(/Finished dev profile/)).toBeTruthy();

    // Expand paginated output on running shell.
    const viewButtons = screen.getAllByRole('button', { name: '查看输出' });
    fireEvent.click(viewButtons[0]);
    expect(await screen.findByText(/serving line 1/)).toBeTruthy();

    // Load page 2 via "加载更多".
    fireEvent.click(screen.getByRole('button', { name: '加载更多' }));
    expect(await screen.findByText(/serving line 201/)).toBeTruthy();

    // Two-click cancel confirm: first click arms without POST, second click fires POST .../cancel.
    fireEvent.click(screen.getByRole('button', { name: /终\s*止/ }));
    expect(apiPost).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '再次点击确认终止' }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/s1/bg/bg_run_1/cancel', {}));
    expect(onNotice).toHaveBeenCalled();
  });

  it('hides cancel button for read-only viewer role', async () => {
    setState({ identity: { name: 'viewer', role: 'viewer' } });
    render(<BgDrawer open sessionId="s1" liveTurns={[]} onClose={vi.fn()} />);

    expect(await screen.findByText('bg_run_1')).toBeTruthy();
    expect(screen.queryByRole('button', { name: /终\s*止/ })).toBeNull();
    expect(screen.getAllByRole('button', { name: '查看输出' }).length).toBe(2);
  });

  it('shows empty state when no background shells exist', async () => {
    apiGet.mockResolvedValueOnce({ shells: [] });
    render(<BgDrawer open sessionId="s1" liveTurns={[]} onClose={vi.fn()} />);
    expect(await screen.findByText('当前会话暂无后台 Shell')).toBeTruthy();
  });

  it('surfaces real list load and cancel errors with working retry actions', async () => {
    apiGet.mockRejectedValueOnce(new Error('network timeout'));
    render(<BgDrawer open sessionId="s1" liveTurns={[]} onClose={vi.fn()} />);

    expect(await screen.findByText('network timeout')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /重\s*试/ }));
    expect(await screen.findByText('bg_run_1')).toBeTruthy();

    // Cancel failure shows real error Alert and allows direct retry.
    apiPost.mockRejectedValueOnce(new Error('background shell is not running'));
    fireEvent.click(screen.getByRole('button', { name: /终\s*止/ }));
    fireEvent.click(screen.getByRole('button', { name: '再次点击确认终止' }));
    expect(await screen.findByText('background shell is not running')).toBeTruthy();

    apiPost.mockResolvedValueOnce({ ok: true });
    fireEvent.click(screen.getByRole('button', { name: /重\s*试/ }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledTimes(2));
  });
});
